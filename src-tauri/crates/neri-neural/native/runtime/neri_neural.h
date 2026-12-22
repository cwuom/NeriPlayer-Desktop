// 推理运行库的 C 接口：把一个 ExecuTorch（.pte）模型当成「一段浮点输入 → 一段浮点输出」的函数来用。
//
// 只支持整张图都交给 XNNPACK 的模型（卡拉 OK 人声分离与歌词对齐用的都是），运行库里没有别的算子。
// 除 neri_neural_abi 外，函数都不会抛异常，出错时把原因写进 error。
#ifndef NERI_NEURAL_H
#define NERI_NEURAL_H

#include <stddef.h>
#include <stdint.h>

#if defined(_WIN32)
#define NERI_NEURAL_API __declspec(dllexport)
#else
#define NERI_NEURAL_API __attribute__((visibility("default")))
#endif

#ifdef __cplusplus
extern "C" {
#endif

// 接口改变时加一；宿主加载后先核对，不一致就当作没有运行库
#define NERI_NEURAL_ABI 1

typedef struct NeriNeuralModel NeriNeuralModel;

NERI_NEURAL_API uint32_t neri_neural_abi(void);

// path 是 UTF-8；threads 是推理用的线程数（含调用线程），每个模型有自己的线程池。
// 失败返回 NULL
NERI_NEURAL_API NeriNeuralModel* neri_neural_open(
    const char* path, uint32_t threads, char* error, size_t error_size);

// 第一个输入 / 第一个输出的浮点数个数
NERI_NEURAL_API size_t neri_neural_input_len(const NeriNeuralModel* model);
NERI_NEURAL_API size_t neri_neural_output_len(const NeriNeuralModel* model);

// 输入缓冲由模型持有，写满后调用 run；输出指针在下一次 run 或 close 之前有效。
// 同一个模型不能同时在两个线程上使用
NERI_NEURAL_API float* neri_neural_input(NeriNeuralModel* model);
NERI_NEURAL_API const float* neri_neural_run(
    NeriNeuralModel* model, char* error, size_t error_size);

NERI_NEURAL_API void neri_neural_close(NeriNeuralModel* model);

#ifdef __cplusplus
}
#endif

#endif
