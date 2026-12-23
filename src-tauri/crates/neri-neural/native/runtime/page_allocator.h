// 模型的工作区、输入和输出都是几 MB 到上百 MB 的大块，直接向系统要整页，释放时立即归还。
// 通用分配器会把这么大的块留着备用（macOS 上标准模型卸载后仍占约 70 MB），「空闲时不占内存」就做不到
#pragma once

#include <cstddef>
#include <memory>

namespace neri {

// 对齐到 64 字节；内容全为零。内存不足时返回空
void* allocate_pages(size_t size);
void release_pages(void* pointer);

struct PagesDeleter {
    void operator()(void* pointer) const { release_pages(pointer); }
};

using ByteBuffer = std::unique_ptr<unsigned char, PagesDeleter>;
using FloatBuffer = std::unique_ptr<float, PagesDeleter>;

}  // namespace neri
