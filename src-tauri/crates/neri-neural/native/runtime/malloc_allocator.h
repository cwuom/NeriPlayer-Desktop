// 按需向系统要内存的 ExecuTorch 分配器：模型载入时要多少分多少，销毁或 reset 时一起归还
#pragma once

#include <cstdint>
#include <cstdlib>
#include <vector>

#include <executorch/runtime/core/memory_allocator.h>

namespace neri {

class MallocAllocator final : public executorch::runtime::MemoryAllocator {
public:
    MallocAllocator() : MemoryAllocator(0, nullptr) {}
    ~MallocAllocator() override { reset(); }

    MallocAllocator(const MallocAllocator&) = delete;
    MallocAllocator& operator=(const MallocAllocator&) = delete;

    void* allocate(size_t size, size_t alignment = kDefaultAlignment) override {
        if (!isPowerOf2(alignment) || size > SIZE_MAX - alignment) return nullptr;
        void* block = std::malloc(size + alignment);
        if (block == nullptr) return nullptr;
        blocks_.push_back(block);
        return alignPointer(block, alignment);
    }

    void reset() override {
        for (void* block : blocks_) std::free(block);
        blocks_.clear();
    }

private:
    std::vector<void*> blocks_;
};

}  // namespace neri
