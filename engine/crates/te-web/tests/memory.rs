//! How much memory a small page may make the browser take. Alone in its test program, which counts what
//! is allocated.

mod common;

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};

use common::{Reply, Screen, Server};
use te_web::Config;

static USED: AtomicUsize = AtomicUsize::new(0);
static MOST: AtomicUsize = AtomicUsize::new(0);

/// The allocator of the system, keeping count.
struct Counting;

// SAFETY: every call goes on to the system allocator with the same arguments; only counters are added.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let used = USED.fetch_add(layout.size(), Ordering::Relaxed) + layout.size();
        MOST.fetch_max(used, Ordering::Relaxed);
        // SAFETY: the caller keeps the contract of `alloc`.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        USED.fetch_sub(layout.size(), Ordering::Relaxed);
        // SAFETY: the caller keeps the contract of `dealloc`.
        unsafe { System.dealloc(pointer, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

#[test]
fn a_small_style_sheet_does_not_take_much_memory() {
    // Some twenty kilobytes that put three million declarations on every element.
    let html = format!(
        "<style>{} {{ {} }}</style><p>x",
        vec!["*"; 3000].join(","),
        "color:red;".repeat(1000)
    );
    let server = Server::start(move |_| Reply::html(html.clone()));
    let mut screen = Screen::new(Config::default());
    let before = USED.load(Ordering::Relaxed);
    MOST.store(before, Ordering::Relaxed);
    screen.open(&server.url("/"));
    let taken = MOST.load(Ordering::Relaxed) - before;
    assert!(taken < 32 << 20, "{} MB", taken >> 20);
}
