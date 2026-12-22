// 以只读内存映射提供模型文件：XNNPACK 把权重重排进自己的缓冲后，这些页可以随时被系统回收，不计入常驻内存
#pragma once

#include <cstddef>
#include <cstdint>

#include <executorch/runtime/core/data_loader.h>

namespace neri {

class MappedFile final : public executorch::runtime::DataLoader {
public:
    MappedFile() = default;
    ~MappedFile() override;

    MappedFile(const MappedFile&) = delete;
    MappedFile& operator=(const MappedFile&) = delete;

    bool open(const char* utf8_path);

    executorch::runtime::Result<executorch::runtime::FreeableBuffer> load(
        size_t offset, size_t size, const SegmentInfo& segment) const override;
    executorch::runtime::Result<size_t> size() const override;

private:
    const uint8_t* data_ = nullptr;
    size_t size_ = 0;
};

}  // namespace neri
