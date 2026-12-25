use std::alloc::{alloc, alloc_zeroed, dealloc, realloc, Layout};
use std::cell::Cell;
use std::ptr;
use std::rc::Rc;

use rquickjs::allocator::Allocator;

/// 块头里记着这一块多大。取 16 字节，后面的内容仍按最大的基本类型对齐
const HEADER: usize = 16;

/// 一个模组用掉了多少内存。到了上限的那一刻记下来，脚本自己接住了异常也算
pub(crate) struct Heap {
    used: Cell<usize>,
    limit: usize,
    exhausted: Cell<bool>,
}

impl Heap {
    pub(crate) fn new(limit: usize) -> Rc<Self> {
        Rc::new(Self {
            used: Cell::new(0),
            limit,
            exhausted: Cell::new(false),
        })
    }

    pub(crate) fn exhausted(&self) -> bool {
        self.exhausted.get()
    }

    pub(crate) fn reset(&self) {
        self.exhausted.set(false);
    }

    fn reserve(&self, size: usize) -> bool {
        let fits = self
            .used
            .get()
            .checked_add(size)
            .is_some_and(|total| total <= self.limit);
        if !fits {
            self.exhausted.set(true);
        }
        fits
    }
}

pub(crate) struct HeapAllocator(pub(crate) Rc<Heap>);

fn layout(size: usize) -> Option<Layout> {
    Layout::from_size_align(size.checked_add(HEADER)?, HEADER).ok()
}

impl HeapAllocator {
    fn take(&self, size: usize, allocate: unsafe fn(Layout) -> *mut u8) -> *mut u8 {
        let Some(layout) = layout(size).filter(|_| self.0.reserve(size)) else {
            self.0.exhausted.set(true);
            return ptr::null_mut();
        };
        // SAFETY: 布局至少有一个块头那么大
        let block = unsafe { allocate(layout) };
        if block.is_null() {
            self.0.exhausted.set(true);
            return block;
        }
        self.0.used.set(self.0.used.get() + size);
        // SAFETY: 刚分配的块开头足够放下大小
        unsafe {
            block.cast::<usize>().write(size);
            block.add(HEADER)
        }
    }

    /// SAFETY: `block` 必须由这个分配器给出
    unsafe fn size_of(block: *mut u8) -> usize {
        block.sub(HEADER).cast::<usize>().read()
    }
}

// SAFETY: 每一块都带着自己的大小，返回的地址按 16 字节对齐
unsafe impl Allocator for HeapAllocator {
    fn alloc(&mut self, size: usize) -> *mut u8 {
        self.take(size, alloc)
    }

    fn calloc(&mut self, count: usize, size: usize) -> *mut u8 {
        match count.checked_mul(size) {
            Some(total) => self.take(total, alloc_zeroed),
            None => {
                self.0.exhausted.set(true);
                ptr::null_mut()
            }
        }
    }

    unsafe fn dealloc(&mut self, block: *mut u8) {
        let size = Self::size_of(block);
        self.0.used.set(self.0.used.get() - size);
        dealloc(
            block.sub(HEADER),
            Layout::from_size_align_unchecked(size + HEADER, HEADER),
        );
    }

    unsafe fn realloc(&mut self, block: *mut u8, new_size: usize) -> *mut u8 {
        let previous = Self::size_of(block);
        let grown = new_size.saturating_sub(previous);
        if layout(new_size).is_none() || (grown > 0 && !self.0.reserve(grown)) {
            self.0.exhausted.set(true);
            return ptr::null_mut();
        }
        let old = Layout::from_size_align_unchecked(previous + HEADER, HEADER);
        let resized = realloc(block.sub(HEADER), old, new_size + HEADER);
        if resized.is_null() {
            self.0.exhausted.set(true);
            return resized;
        }
        self.0.used.set(self.0.used.get() - previous + new_size);
        resized.cast::<usize>().write(new_size);
        resized.add(HEADER)
    }

    unsafe fn usable_size(block: *mut u8) -> usize {
        Self::size_of(block)
    }
}
