//! Memory for big pictures. What a Mac app frees usually stays with it, in case
//! it's needed again. For a picture of the whole window that's tens of MB, so
//! those get memory of their own from the system, and it's given back at once.
//! On Windows nothing changes: there big blocks work like this already.

use std::alloc::{GlobalAlloc, Layout, System};

/// From this size on. What's made for every picture of an animation is smaller.
#[cfg(target_os = "macos")]
const BIG: usize = 4 << 20;

/// The allocator of the whole program (src-tauri/src/main.rs).
pub struct Big;

// SAFETY: blocks of either kind come from and go back to the same place, which
// the size alone decides; and it's the same size for both.
unsafe impl GlobalAlloc for Big {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        #[cfg(target_os = "macos")]
        if own(l) {
            return pages::get(l.size());
        }
        System.alloc(l)
    }

    unsafe fn alloc_zeroed(&self, l: Layout) -> *mut u8 {
        #[cfg(target_os = "macos")]
        if own(l) {
            // The system gives out only zeros.
            return pages::get(l.size());
        }
        System.alloc_zeroed(l)
    }

    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        #[cfg(target_os = "macos")]
        if own(l) {
            return pages::give_back(p, l.size());
        }
        System.dealloc(p, l)
    }

    unsafe fn realloc(&self, p: *mut u8, l: Layout, size: usize) -> *mut u8 {
        #[cfg(target_os = "macos")]
        {
            let new = Layout::from_size_align_unchecked(size, l.align());
            if own(l) || own(new) {
                let to = self.alloc(new);
                if !to.is_null() {
                    std::ptr::copy_nonoverlapping(p, to, l.size().min(size));
                    self.dealloc(p, l);
                }
                return to;
            }
        }
        System.realloc(p, l, size)
    }
}

/// Pages are aligned to at least 4 KB, more than anything here asks for.
#[cfg(target_os = "macos")]
fn own(l: Layout) -> bool {
    l.size() >= BIG && l.align() <= 4096
}

#[cfg(target_os = "macos")]
mod pages {
    use std::ffi::c_void;

    extern "C" {
        fn mmap(at: *mut c_void, len: usize, how: i32, flags: i32, file: i32, from: i64) -> *mut c_void;
        fn munmap(at: *mut c_void, len: usize) -> i32;
    }
    const READ_WRITE: i32 = 0x1 | 0x2;
    const PRIVATE_ANON: i32 = 0x0002 | 0x1000;

    pub unsafe fn get(len: usize) -> *mut u8 {
        let p = mmap(std::ptr::null_mut(), len, READ_WRITE, PRIVATE_ANON, -1, 0);
        if p as isize == -1 { std::ptr::null_mut() } else { p.cast() }
    }

    pub unsafe fn give_back(p: *mut u8, len: usize) {
        munmap(p.cast(), len);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_block_keeps_its_content_across_the_limit() {
        // SAFETY: each block is used within its size and freed once.
        unsafe {
            let small = Layout::from_size_align(1 << 20, 8).unwrap();
            let p = Big.alloc(small);
            p.write_bytes(7, 1 << 20);
            let p = Big.realloc(p, small, 9 << 20);
            let big = Layout::from_size_align(9 << 20, 8).unwrap();
            assert!((0..1 << 20).step_by(4096).all(|i| *p.add(i) == 7));
            p.add((9 << 20) - 1).write(3);
            let p = Big.realloc(p, big, 1 << 20);
            assert!((0..1 << 20).step_by(4096).all(|i| *p.add(i) == 7));
            Big.dealloc(p, small);
            let p = Big.alloc_zeroed(big);
            assert!((0..9 << 20).step_by(4096).all(|i| *p.add(i) == 0));
            Big.dealloc(p, big);
        }
    }
}
