#include "mapped_file.h"

#if defined(_WIN32)
#define WIN32_LEAN_AND_MEAN
#ifndef NOMINMAX
#define NOMINMAX
#endif
#include <windows.h>

#include <string>
#else
#include <fcntl.h>
#include <sys/mman.h>
#include <sys/stat.h>
#include <unistd.h>
#endif

using executorch::runtime::Error;
using executorch::runtime::FreeableBuffer;
using executorch::runtime::Result;

namespace neri {

#if defined(_WIN32)

bool MappedFile::open(const char* utf8_path) {
    const int length = MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, utf8_path, -1, nullptr, 0);
    if (length <= 0) return false;
    std::wstring path(static_cast<size_t>(length), L'\0');
    MultiByteToWideChar(CP_UTF8, 0, utf8_path, -1, path.data(), length);
    // 允许删除：正在使用旧模型时也能安装新版本或清除模型
    HANDLE file = CreateFileW(path.c_str(), GENERIC_READ, FILE_SHARE_READ | FILE_SHARE_DELETE, nullptr,
                              OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL, nullptr);
    if (file == INVALID_HANDLE_VALUE) return false;
    LARGE_INTEGER size{};
    HANDLE mapping = nullptr;
    if (GetFileSizeEx(file, &size) && size.QuadPart > 0) {
        mapping = CreateFileMappingW(file, nullptr, PAGE_READONLY, 0, 0, nullptr);
    }
    CloseHandle(file);
    if (mapping == nullptr) return false;
    data_ = static_cast<const uint8_t*>(MapViewOfFile(mapping, FILE_MAP_READ, 0, 0, 0));
    CloseHandle(mapping);
    size_ = data_ == nullptr ? 0 : static_cast<size_t>(size.QuadPart);
    return data_ != nullptr;
}

MappedFile::~MappedFile() {
    if (data_ != nullptr) UnmapViewOfFile(data_);
}

#else

bool MappedFile::open(const char* utf8_path) {
    const int file = ::open(utf8_path, O_RDONLY | O_CLOEXEC);
    if (file < 0) return false;
    struct stat info {};
    void* mapped = MAP_FAILED;
    if (fstat(file, &info) == 0 && info.st_size > 0) {
        mapped = mmap(nullptr, static_cast<size_t>(info.st_size), PROT_READ, MAP_PRIVATE, file, 0);
    }
    ::close(file);
    if (mapped == MAP_FAILED) return false;
    data_ = static_cast<const uint8_t*>(mapped);
    size_ = static_cast<size_t>(info.st_size);
    return true;
}

MappedFile::~MappedFile() {
    if (data_ != nullptr) munmap(const_cast<uint8_t*>(data_), size_);
}

#endif

Result<FreeableBuffer> MappedFile::load(size_t offset, size_t size, const SegmentInfo&) const {
    if (data_ == nullptr || offset > size_ || size > size_ - offset) return Error::InvalidArgument;
    return FreeableBuffer(data_ + offset, size, nullptr);
}

Result<size_t> MappedFile::size() const { return size_; }

}  // namespace neri
