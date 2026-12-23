#include "neri_neural.h"

#include <array>
#include <atomic>
#include <cstdarg>
#include <cstdio>
#include <memory>
#include <new>
#include <string>
#include <vector>

#include <pthreadpool.h>

#include <executorch/backends/xnnpack/runtime/XNNPACKBackend.h>
#include <executorch/extension/threadpool/threadpool.h>
#include <executorch/runtime/backend/backend_options_map.h>
#include <executorch/runtime/backend/options.h>
#include <executorch/runtime/executor/memory_manager.h>
#include <executorch/runtime/executor/method.h>
#include <executorch/runtime/executor/program.h>
#include <executorch/runtime/platform/runtime.h>

#include "malloc_allocator.h"
#include "mapped_file.h"
#include "page_allocator.h"

using executorch::aten::ScalarType;
using executorch::aten::TensorImpl;
using executorch::runtime::Error;
using executorch::runtime::EValue;
using executorch::runtime::HierarchicalAllocator;
using executorch::runtime::MemoryManager;
using executorch::runtime::Method;
using executorch::runtime::Program;
using executorch::runtime::Span;

namespace {

constexpr const char* kMethod = "forward";

// XNNPACK 在建运行时的那一刻取一次线程池指针并一直用下去。模型在本线程上载入期间把自己的池子放在这里，
// 于是每个模型各用各的线程数，互不影响，也不需要整个进程共用一个池
thread_local pthreadpool_t current_pool = nullptr;

struct PoolScope {
    explicit PoolScope(pthreadpool_t pool) { current_pool = pool; }
    ~PoolScope() { current_pool = nullptr; }
};

// 分批计算的模型里同一份权重会被几十个节点用到，不经过权重缓存就会各打包一份：极致模型因此多占约 300 MB。
//
// 缓存按「路径」分实例，执行时要锁住自己的实例，所以每个模型用一个不同的名字，免得人声分离和歌词对齐互相等。
// 名字故意取成打不开的路径：打包结果只留在内存里，不会写成文件
executorch::runtime::BackendOption private_weights_cache() {
    static std::atomic<uint32_t> serial{0};
    std::array<char, executorch::runtime::kMaxOptionValueLength> name{};
    std::snprintf(name.data(), name.size(), "/dev/null/neri-%u", serial.fetch_add(1));
    executorch::runtime::BackendOption option;
    std::snprintf(option.key, sizeof(option.key), "%s", executorch::backends::xnnpack::packed_cache_path_option_key);
    option.value = name;
    return option;
}

void describe(char* target, size_t size, const char* format, ...) {
    if (target == nullptr || size == 0) return;
    va_list args;
    va_start(args, format);
    std::vsnprintf(target, size, format, args);
    va_end(args);
}

}  // namespace

namespace executorch::extension::threadpool {

pthreadpool_t get_pthreadpool() { return current_pool; }

}  // namespace executorch::extension::threadpool

struct NeriNeuralModel {
    // 声明顺序就是依赖顺序，析构时倒着来：先销毁 method，再放线程池和映射
    std::unique_ptr<pthreadpool, decltype(&pthreadpool_destroy)> pool{nullptr, &pthreadpool_destroy};
    neri::MappedFile file;
    std::unique_ptr<Program> program;
    neri::MallocAllocator method_memory;
    neri::MallocAllocator temporary_memory;
    std::vector<neri::ByteBuffer> planned;
    std::vector<Span<uint8_t>> planned_spans;
    std::unique_ptr<HierarchicalAllocator> planned_memory;
    std::unique_ptr<MemoryManager> memory;
    std::unique_ptr<Method> method;
    std::vector<TensorImpl::SizesType> input_sizes;
    std::vector<TensorImpl::DimOrderType> input_order;
    std::vector<TensorImpl::StridesType> input_strides;
    neri::FloatBuffer input;
    std::unique_ptr<TensorImpl> input_tensor;
    size_t input_len = 0;
    size_t output_len = 0;
};

namespace {

// 失败时返回说明，成功返回空串
std::string load(NeriNeuralModel& model, const char* path, uint32_t threads) {
    executorch::runtime::runtime_init();
    if (!model.file.open(path)) return "cannot open the model file";
    if (threads > 1) {
        model.pool.reset(pthreadpool_create(threads));
        if (model.pool == nullptr) return "cannot start the inference threads";
    }

    auto program = Program::load(&model.file, Program::Verification::InternalConsistency);
    if (!program.ok()) return "not a usable model file, error " + std::to_string(static_cast<int>(program.error()));
    model.program = std::make_unique<Program>(std::move(*program));

    auto meta = model.program->method_meta(kMethod);
    if (!meta.ok()) return "the model has no forward method";
    for (size_t index = 0; index < meta->num_memory_planned_buffers(); ++index) {
        auto size = meta->memory_planned_buffer_size(index);
        if (!size.ok()) return "invalid memory plan";
        model.planned.emplace_back(static_cast<unsigned char*>(neri::allocate_pages(static_cast<size_t>(*size))));
        if (model.planned.back() == nullptr) return "not enough memory";
        model.planned_spans.emplace_back(model.planned.back().get(), static_cast<size_t>(*size));
    }
    model.planned_memory = std::make_unique<HierarchicalAllocator>(
        Span<Span<uint8_t>>(model.planned_spans.data(), model.planned_spans.size()));
    model.memory = std::make_unique<MemoryManager>(
        &model.method_memory, model.planned_memory.get(), &model.temporary_memory);

    {
        PoolScope scope(model.pool.get());
        executorch::runtime::BackendOption cache = private_weights_cache();
        executorch::runtime::LoadBackendOptionsMap options;
        if (options.set_options(executorch::backends::xnnpack::xnnpack_backend_key, {&cache, 1}) != Error::Ok) {
            return "cannot configure the inference backend";
        }
        auto method = model.program->load_method(kMethod, model.memory.get(), nullptr, nullptr, &options);
        if (!method.ok()) return "cannot prepare the model, error " + std::to_string(static_cast<int>(method.error()));
        model.method = std::make_unique<Method>(std::move(*method));
    }

    if (model.method->inputs_size() != 1 || model.method->outputs_size() < 1) return "unexpected model signature";
    auto input = meta->input_tensor_meta(0);
    auto output = meta->output_tensor_meta(0);
    if (!input.ok() || !output.ok() || input->scalar_type() != ScalarType::Float ||
        output->scalar_type() != ScalarType::Float) {
        return "the model input and output must be float32";
    }
    model.input_len = input->nbytes() / sizeof(float);
    model.output_len = output->nbytes() / sizeof(float);

    const size_t rank = input->sizes().size();
    model.input_sizes.assign(input->sizes().begin(), input->sizes().end());
    model.input_order.resize(rank);
    model.input_strides.resize(rank);
    TensorImpl::StridesType stride = 1;
    for (size_t axis = rank; axis-- > 0;) {
        model.input_order[axis] = static_cast<TensorImpl::DimOrderType>(axis);
        model.input_strides[axis] = stride;
        stride *= model.input_sizes[axis];
    }
    model.input.reset(static_cast<float*>(neri::allocate_pages(model.input_len * sizeof(float))));
    if (model.input == nullptr) return "not enough memory";
    model.input_tensor = std::make_unique<TensorImpl>(
        ScalarType::Float, static_cast<ssize_t>(rank), model.input_sizes.data(), model.input.get(),
        model.input_order.data(), model.input_strides.data());
    // 输入一直指向同一块内存，设一次就够；图里若给输入规划了内存，execute 前还要再拷，所以放在 run 里
    return {};
}

}  // namespace

extern "C" {

uint32_t neri_neural_abi(void) { return NERI_NEURAL_ABI; }

NeriNeuralModel* neri_neural_open(const char* path, uint32_t threads, char* error, size_t error_size) {
    describe(error, error_size, "%s", "");
    try {
        auto model = std::make_unique<NeriNeuralModel>();
        const std::string failure = load(*model, path, threads);
        if (!failure.empty()) {
            describe(error, error_size, "%s", failure.c_str());
            return nullptr;
        }
        return model.release();
    } catch (const std::bad_alloc&) {
        describe(error, error_size, "%s", "not enough memory");
    } catch (...) {
        describe(error, error_size, "%s", "unexpected failure while loading the model");
    }
    return nullptr;
}

size_t neri_neural_input_len(const NeriNeuralModel* model) { return model->input_len; }

size_t neri_neural_output_len(const NeriNeuralModel* model) { return model->output_len; }

float* neri_neural_input(NeriNeuralModel* model) { return model->input.get(); }

const float* neri_neural_run(NeriNeuralModel* model, char* error, size_t error_size) {
    describe(error, error_size, "%s", "");
    try {
        Error status = model->method->set_input(
            EValue(executorch::aten::Tensor(model->input_tensor.get())), 0);
        if (status == Error::Ok) status = model->method->execute();
        model->temporary_memory.reset();
        if (status != Error::Ok) {
            describe(error, error_size, "inference failed, error %d", static_cast<int>(status));
            return nullptr;
        }
        const EValue& output = model->method->get_output(0);
        if (!output.isTensor() || static_cast<size_t>(output.toTensor().numel()) != model->output_len) {
            describe(error, error_size, "%s", "unexpected model output");
            return nullptr;
        }
        return output.toTensor().const_data_ptr<float>();
    } catch (...) {
        describe(error, error_size, "%s", "unexpected failure during inference");
        return nullptr;
    }
}

void neri_neural_close(NeriNeuralModel* model) { delete model; }

}  // extern "C"
