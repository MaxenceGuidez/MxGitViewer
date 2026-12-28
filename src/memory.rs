//! Gives the memory of large documents back to the system once they are closed: the allocator keeps it otherwise.

/// Runs `work` on a thread of its own. What a thread allocates can only be given back once that thread has ended.
pub fn on_own_thread<T: Send>(work: impl FnOnce() -> T + Send) -> T {
    let result: std::thread::Result<T> = std::thread::scope(|scope| scope.spawn(work).join());
    result.unwrap_or_else(|panic| std::panic::resume_unwind(panic))
}

/// Returns what this thread and the ones that ended do not use anymore.
pub fn give_back() {
    // SAFETY: can be called at any time, from any thread
    unsafe { mimalloc::sys::mi_collect(true) };
}
