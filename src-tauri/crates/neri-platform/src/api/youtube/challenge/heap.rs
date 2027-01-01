//! 求解脚本专用的内存。解析一份 player 会用掉两百多 MB，系统分配器在释放后仍留着一大半备用
//! （macOS 上实测 130 MB，很久都不归还）。这里直接向系统成片地要，引擎销毁时整片还回去

use std::ptr;

use dlmalloc::Dlmalloc;
use rquickjs::allocator::Allocator;

/// 块头里记着这一块多大，QuickJS 靠它统计用量和执行内存上限。取 16 字节，内容仍按最大的基本类型对齐
const HEADER: usize = 16;
/// 每次向系统要的大小。默认的 64 KB 会让一次解析多出几千次系统调用
const GRANULARITY: usize = 1024 * 1024;

/// 只在销毁时才取出，其余时候总有值
pub(super) struct SolverHeap(Option<Dlmalloc>);

impl SolverHeap {
    pub(super) fn new() -> Self {
        let mut heap = Dlmalloc::new();
        heap.set_granularity(GRANULARITY);
        Self(Some(heap))
    }

    /// 写好块头，返回给引擎的是块头之后的地址
    ///
    /// SAFETY: `block` 为空，或至少有 `size + HEADER` 字节可写
    unsafe fn labelled(block: *mut u8, size: usize) -> *mut u8 {
        if block.is_null() {
            return block;
        }
        block.cast::<usize>().write(size);
        block.add(HEADER)
    }
}

impl Drop for SolverHeap {
    fn drop(&mut self) {
        if let Some(heap) = self.0.take() {
            // SAFETY: rquickjs 先释放引擎再释放分配器，这时已经没有指向这片内存的地址
            unsafe { heap.destroy() };
        }
    }
}

// SAFETY: 每一块都带着自己的大小，返回的地址按 16 字节对齐，失败时返回空指针
unsafe impl Allocator for SolverHeap {
    fn alloc(&mut self, size: usize) -> *mut u8 {
        let (Some(heap), Some(total)) = (self.0.as_mut(), size.checked_add(HEADER)) else {
            return ptr::null_mut();
        };
        // SAFETY: 分到的块有 total 字节
        unsafe { Self::labelled(heap.c_malloc(total), size) }
    }

    fn calloc(&mut self, count: usize, size: usize) -> *mut u8 {
        let Some(total) = count.checked_mul(size) else {
            return ptr::null_mut();
        };
        let block = self.alloc(total);
        if !block.is_null() {
            // SAFETY: 刚分到的块有 total 字节
            unsafe { block.write_bytes(0, total) };
        }
        block
    }

    unsafe fn dealloc(&mut self, block: *mut u8) {
        if let (Some(heap), false) = (self.0.as_mut(), block.is_null()) {
            heap.c_free(block.sub(HEADER));
        }
    }

    unsafe fn realloc(&mut self, block: *mut u8, new_size: usize) -> *mut u8 {
        if block.is_null() {
            return self.alloc(new_size);
        }
        let (Some(heap), Some(total)) = (self.0.as_mut(), new_size.checked_add(HEADER)) else {
            return ptr::null_mut();
        };
        Self::labelled(heap.c_realloc(block.sub(HEADER), total), new_size)
    }

    unsafe fn usable_size(block: *mut u8) -> usize {
        block.sub(HEADER).cast::<usize>().read()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_keep_their_content_size_and_alignment() {
        let mut heap = SolverHeap::new();
        // SAFETY: 每个地址都来自同一个 heap，释放后不再使用
        unsafe {
            for size in [0, 1, 24, 4096, 3 * 1024 * 1024] {
                let block = heap.alloc(size);
                assert_eq!(block as usize % HEADER, 0);
                assert_eq!(SolverHeap::usable_size(block), size);
                block.write_bytes(7, size);
                let grown = heap.realloc(block, size + 1000);
                assert_eq!(SolverHeap::usable_size(grown), size + 1000);
                assert!(std::slice::from_raw_parts(grown, size)
                    .iter()
                    .all(|byte| *byte == 7));
                let shrunk = heap.realloc(grown, size / 2);
                assert!(std::slice::from_raw_parts(shrunk, size / 2)
                    .iter()
                    .all(|byte| *byte == 7));
                heap.dealloc(shrunk);
            }
            let zeroed = heap.calloc(100, 8);
            assert!(std::slice::from_raw_parts(zeroed, 800)
                .iter()
                .all(|byte| *byte == 0));
            let fresh = heap.realloc(ptr::null_mut(), 8);
            assert!(!fresh.is_null());
            heap.dealloc(ptr::null_mut());
        }
    }

    #[test]
    fn sizes_that_overflow_fail_instead_of_wrapping() {
        let mut heap = SolverHeap::new();
        assert!(heap.alloc(usize::MAX).is_null());
        assert!(heap.calloc(usize::MAX, 2).is_null());
        let block = heap.alloc(8);
        // SAFETY: 扩容失败时原来的块仍然有效，由下一行释放
        unsafe {
            assert!(heap.realloc(block, usize::MAX).is_null());
            heap.dealloc(block);
        }
    }
}
