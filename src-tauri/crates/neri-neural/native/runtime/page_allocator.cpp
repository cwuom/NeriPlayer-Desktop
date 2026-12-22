#include "page_allocator.h"

#include <cstdint>
#include <cstdlib>
#include <cstring>

#include <xnnpack.h>

#if defined(_WIN32)
#define WIN32_LEAN_AND_MEAN
#ifndef NOMINMAX
#define NOMINMAX
#endif
#include <windows.h>
#else
#include <sys/mman.h>
#endif

namespace neri {
namespace {

constexpr size_t kPageThreshold = size_t{1} << 20;
constexpr size_t kDefaultAlignment = 64;

// 放在每个对齐块的正前方，释放时靠它找到原始地址
struct Header {
    void* base;
    // 0 表示来自 malloc
    size_t mapped;
};

void* map_pages(size_t size) {
#if defined(_WIN32)
    return VirtualAlloc(nullptr, size, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE);
#else
    void* pages = mmap(nullptr, size, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    return pages == MAP_FAILED ? nullptr : pages;
#endif
}

void unmap_pages(void* pages, size_t size) {
#if defined(_WIN32)
    (void)size;
    VirtualFree(pages, 0, MEM_RELEASE);
#else
    munmap(pages, size);
#endif
}

void* aligned_allocate(void*, size_t alignment, size_t size) {
    const size_t extra = alignment + sizeof(Header);
    if (size > SIZE_MAX - extra) return nullptr;
    const size_t total = size + extra;
    const bool pages = total >= kPageThreshold;
    void* base = pages ? map_pages(total) : std::malloc(total);
    if (base == nullptr) return nullptr;
    const uintptr_t start = reinterpret_cast<uintptr_t>(base) + sizeof(Header);
    const uintptr_t aligned = (start + alignment - 1) & ~(static_cast<uintptr_t>(alignment) - 1);
    // 用到的对齐都不小于 Header 的对齐，往前退一个 Header 仍然对得齐
    reinterpret_cast<Header*>(aligned)[-1] = Header{base, pages ? total : 0};
    return reinterpret_cast<void*>(aligned);
}

void aligned_deallocate(void*, void* pointer) {
    if (pointer == nullptr) return;
    const Header header = static_cast<Header*>(pointer)[-1];
    if (header.mapped > 0) {
        unmap_pages(header.base, header.mapped);
    } else {
        std::free(header.base);
    }
}

}  // namespace

void* allocate_pages(size_t size) {
    void* pointer = aligned_allocate(nullptr, kDefaultAlignment, size);
    // 刚映射的页本来就是零，只有走 malloc 的小块需要清
    if (pointer != nullptr && static_cast<Header*>(pointer)[-1].mapped == 0) std::memset(pointer, 0, size);
    return pointer;
}

void release_pages(void* pointer) { aligned_deallocate(nullptr, pointer); }

}  // namespace neri

// XNNPACK 的默认分配器在静态库里单独成一个目标文件，这里给出同名定义，链接时就不会再取它那一份。
// 不能改用 xnn_initialize 传入：ExecuTorch 的后端在库加载时就已经用默认分配器初始化过，之后传的都不生效
extern "C" {
extern const xnn_allocator xnn_default_allocator;
const xnn_allocator xnn_default_allocator = {
    nullptr,
    [](void*, size_t size) { return std::malloc(size); },
    [](void*, void* pointer, size_t size) { return std::realloc(pointer, size); },
    [](void*, void* pointer) { std::free(pointer); },
    neri::aligned_allocate,
    neri::aligned_deallocate,
};
}
