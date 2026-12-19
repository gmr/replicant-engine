//! PDF text extraction in a child process. A damaged or hostile PDF can make the
//! parser use a large quantity of memory (a compressed stream can expand to
//! gigabytes) or run for a long time. The child is the same executable, started
//! with the `pdf-text` subcommand. It has a heap limit, and the daemon kills it
//! at the time limit. macOS ignores `RLIMIT_AS` and `RLIMIT_DATA`, so the heap
//! limit is a counting allocator, not an operating-system limit.
use std::{
    alloc::{GlobalAlloc, Layout, System},
    io::{Read, Write},
    process::Stdio,
    sync::atomic::{AtomicIsize, AtomicUsize, Ordering},
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::Command,
};

const MEMORY_BYTES: usize = 512 * 1024 * 1024;
const TEXT_BYTES: usize = 4 * crate::continuity::MAX_WORK_BYTES;
const UNREADABLE: &str = "pdf_could_not_be_read";

static LIMIT: AtomicUsize = AtomicUsize::new(0);
static USED: AtomicIsize = AtomicIsize::new(0);

/// The global allocator of the executable. Until `pdf-text` sets a limit, it
/// only forwards to the system allocator.
pub struct CappedAllocator;

fn reserve(bytes: usize) -> bool {
    let limit = LIMIT.load(Ordering::Relaxed);
    if limit == 0 {
        return true;
    }
    let used = USED.fetch_add(bytes as isize, Ordering::Relaxed) + bytes as isize;
    if used > limit as isize {
        USED.fetch_sub(bytes as isize, Ordering::Relaxed);
        return false;
    }
    true
}

fn release(bytes: usize) {
    if LIMIT.load(Ordering::Relaxed) != 0 {
        USED.fetch_sub(bytes as isize, Ordering::Relaxed);
    }
}

// SAFETY: every call forwards to `System` with the same arguments. A refused
// reservation returns null, which the `GlobalAlloc` contract permits.
unsafe impl GlobalAlloc for CappedAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if !reserve(layout.size()) {
            return std::ptr::null_mut();
        }
        let pointer = unsafe { System.alloc(layout) };
        if pointer.is_null() {
            release(layout.size());
        }
        pointer
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        if !reserve(layout.size()) {
            return std::ptr::null_mut();
        }
        let pointer = unsafe { System.alloc_zeroed(layout) };
        if pointer.is_null() {
            release(layout.size());
        }
        pointer
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        release(layout.size());
        unsafe { System.dealloc(pointer, layout) }
    }

    unsafe fn realloc(&self, pointer: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let grows = new_size > layout.size();
        if grows && !reserve(new_size - layout.size()) {
            return std::ptr::null_mut();
        }
        let moved = unsafe { System.realloc(pointer, layout, new_size) };
        match (moved.is_null(), grows) {
            (true, true) => release(new_size - layout.size()),
            (false, false) => release(layout.size() - new_size),
            _ => {}
        }
        moved
    }
}

/// The `pdf-text` subcommand: read a PDF on stdin and write its text on stdout.
/// When the heap limit is reached, the process aborts.
pub fn child(memory_bytes: usize) -> i32 {
    let mut bytes = Vec::new();
    if std::io::stdin().read_to_end(&mut bytes).is_err() {
        return 1;
    }
    LIMIT.store(memory_bytes, Ordering::Relaxed);
    match pdf_extract::extract_text_from_mem(&bytes) {
        Ok(text) if std::io::stdout().write_all(text.as_bytes()).is_ok() => 0,
        _ => 1,
    }
}

/// Extract the text of a PDF in a child process of this executable.
pub(crate) async fn read(bytes: Vec<u8>) -> Result<String, &'static str> {
    let executable = std::env::current_exe().map_err(|_| UNREADABLE)?;
    let mut command = Command::new(executable);
    command.args(["pdf-text", &MEMORY_BYTES.to_string()]);
    run(command, bytes, Duration::from_secs(20)).await
}

async fn run(
    mut command: Command,
    bytes: Vec<u8>,
    limit: Duration,
) -> Result<String, &'static str> {
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(|_| UNREADABLE)?;
    let mut input = child.stdin.take().ok_or(UNREADABLE)?;
    let output = child.stdout.take().ok_or(UNREADABLE)?;
    let work = async {
        // Dropping `input` after the write closes stdin, so the child starts.
        let write = async move {
            let _ = input.write_all(&bytes).await;
        };
        let mut text = Vec::new();
        let mut output = output.take(TEXT_BYTES as u64 + 1);
        let read = output.read_to_end(&mut text);
        let (_, read) = tokio::join!(write, read);
        read.map_err(|_| UNREADABLE)?;
        if text.len() > TEXT_BYTES {
            return Err("reading_text_too_large");
        }
        if !child.wait().await.map_err(|_| UNREADABLE)?.success() {
            return Err(UNREADABLE);
        }
        String::from_utf8(text).map_err(|_| UNREADABLE)
    };
    // On every early return, dropping `child` kills the process.
    tokio::time::timeout(limit, work)
        .await
        .map_err(|_| "download_timed_out")?
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shell(script: &str) -> Command {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", script]);
        command
    }

    #[tokio::test]
    async fn the_child_is_stopped_at_the_limit_and_a_failure_is_named() {
        let second = Duration::from_secs(1);
        assert_eq!(
            run(shell("cat"), b"text".to_vec(), second).await,
            Ok("text".into())
        );
        assert_eq!(
            run(shell("cat >/dev/null; exit 1"), vec![], second).await,
            Err(UNREADABLE)
        );
        let started = std::time::Instant::now();
        assert_eq!(
            run(shell("sleep 30"), vec![], Duration::from_millis(100)).await,
            Err("download_timed_out")
        );
        assert!(started.elapsed() < second);
        assert_eq!(
            run(shell("head -c 2000000 /dev/zero"), vec![], second).await,
            Err("reading_text_too_large")
        );
    }
}
