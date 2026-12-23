//! The parser, the checks and the formatter are recursive. Their recursion is bounded
//! (`MAX_NESTING`), but the caller's thread may not have room for it (the main thread on Windows has
//! 1 MiB), so they run on a thread of their own with a generous stack.

const STACK_SIZE: usize = 32 * 1024 * 1024;

pub(crate) fn run<T: Send>(work: impl Fn() -> T + Sync) -> T {
    std::thread::scope(|scope| {
        let thread = std::thread::Builder::new()
            .name("tern-syntax".into())
            .stack_size(STACK_SIZE)
            .spawn_scoped(scope, &work);
        match thread {
            Ok(handle) => handle
                .join()
                .unwrap_or_else(|panic| std::panic::resume_unwind(panic)),
            Err(_) => work(),
        }
    })
}
