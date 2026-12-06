//! The browser build's ties to the C library, when it runs Lua.
//!
//! In the browser (`wasm32-unknown-unknown`) the Luau engine is C++ built
//! against the WASI SDK's C library. Two things follow:
//!
//! - **One heap.** The C library manages its own heap in the same linear
//!   memory as Rust's. Two allocators that do not know about each other would
//!   hand out the same bytes, so Rust allocates through the C library's
//!   `posix_memalign` and `free` too (the global allocator below).
//! - **Start-up code once.** C++ runs static constructors before anything
//!   else (Luau registers its settings in them). Unless the program runs them
//!   itself, the linker wraps every function the page calls so that it runs
//!   them again first, and running Luau's twice links its list of settings
//!   into a loop. [`run_constructors`] runs them, once; the game calls it as
//!   it starts, which also tells the linker not to wrap anything.
//!
//! On every other target this crate is empty: the build uses Rust's own
//! allocator, and [`run_constructors`] does nothing.

/// Runs the C++ static constructors, once however often it is called. Call
/// it before anything else in the program (the browser build's start
/// function does).
pub fn run_constructors() {
    #[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
    {
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| {
            unsafe extern "C" {
                fn __wasm_call_ctors();
            }
            // SAFETY: the linker's own constructor runner, with no arguments;
            // `Once` keeps it to one run, as it must be.
            unsafe { __wasm_call_ctors() };
        });
    }
}

#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
mod wasi_libc {
    use std::alloc::{GlobalAlloc, Layout};
    use std::ffi::c_void;

    /// The C library's allocator.
    struct CAllocator;

    unsafe extern "C" {
        fn posix_memalign(ptr: *mut *mut c_void, align: usize, size: usize) -> i32;
        fn free(ptr: *mut c_void);
    }

    // SAFETY: posix_memalign returns memory aligned to at least `align` (raised
    // to a pointer's size, its minimum) and at least `size` bytes long, or
    // reports failure, which becomes a null pointer as GlobalAlloc requires;
    // free takes back exactly what posix_memalign gave.
    unsafe impl GlobalAlloc for CAllocator {
        unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
            let mut ptr = std::ptr::null_mut();
            let align = layout.align().max(size_of::<usize>());
            // SAFETY: `ptr` is a valid place for the result; `align` is a
            // power of two and a multiple of the pointer size.
            if unsafe { posix_memalign(&mut ptr, align, layout.size()) } != 0 {
                return std::ptr::null_mut();
            }
            ptr.cast()
        }

        unsafe fn dealloc(&self, ptr: *mut u8, _: Layout) {
            // SAFETY: `ptr` came from `alloc` above, so from posix_memalign.
            unsafe { free(ptr.cast()) };
        }
    }

    #[global_allocator]
    static ALLOCATOR: CAllocator = CAllocator;
}
