//! A copy of `corral eval` that stays with its request until the audit log has its end.
//!
//! The code runs in the console, not in `corral eval`: when the agent stops waiting for it
//! (its time is up), or whoever runs the agent kills `corral eval`, the code goes on and
//! nobody was left to record what it did. So, just before it types the request, `corral
//! eval` leaves a copy of itself waiting on a pipe, in a session of its own and with no
//! parent, which a tool that kills the agent's command and everything under it doesn't
//! reach, SIGKILL included. When `corral eval` records the request itself, as it almost
//! always does, it says so on the pipe and the copy goes. When the pipe closes without
//! that word, the copy is who records.
//!
//! A copy made with fork, not a second program: what it needs (the files as they were
//! before the request, the rules it was asked under) is already in memory, and a request
//! isn't delayed to write it down for a case that rarely happens.

use std::fs::File;
use std::io::{PipeReader, PipeWriter, Read, Write};
use std::os::fd::AsRawFd;

extern "C" {
    fn fork() -> i32;
    fn setsid() -> i32;
    fn waitpid(pid: i32, status: *mut i32, options: i32) -> i32;
    fn _exit(code: i32) -> !;
    fn dup2(from: i32, to: i32) -> i32;
    fn close(fd: i32) -> i32;
    fn fcntl(fd: i32, cmd: i32, ...) -> i32;
}
const F_GETFD: i32 = 1;
const FD_CLOEXEC: i32 = 1;

/// The request is in the log, with its end: nothing left to do.
const RECORDED: u8 = b'r';
/// `corral eval` stopped waiting and its line says so: only the end is missing.
const GAVE_UP: u8 = b'g';

/// `corral eval`'s side: what it says before it ends. Dropped without a word, or killed,
/// the copy takes the request as one nobody recorded.
pub(crate) struct Witness(PipeWriter);

impl Witness {
    pub(crate) fn recorded(mut self) {
        let _ = self.0.write_all(&[RECORDED]);
    }

    pub(crate) fn gave_up(mut self) {
        let _ = self.0.write_all(&[GAVE_UP]);
    }
}

/// Leave the copy. It runs `to_the_end` when this process ends without having recorded the
/// request's end, told whether it at least recorded that it stopped waiting, and never
/// returns from here. `release`: a lock of this process the copy must not keep taken.
/// None when the copy couldn't be made: the request runs all the same.
pub(crate) fn stay(release: &File, to_the_end: impl FnOnce(bool) + Send) -> Option<Witness> {
    let (reader, writer) = std::io::pipe().ok()?;
    // SAFETY: fork copies only this thread. The others there can be are the ones left
    // behind listing a folder on a drive that doesn't answer (crate::elsewhere), and the one
    // that says a question is waiting, when you answer as it does. They are inside a system
    // call, or waiting for a program, and hold no lock; the allocators Corral uses (glibc,
    // musl, macOS) make themselves usable in the copy. One starting or ending would be
    // different: Rust takes a lock of its own at both, and the copy's first thread would wait
    // for it forever. So threads that finish their work are joined before this (in_parallel).
    match unsafe { fork() } {
        -1 => None,
        0 => {
            drop(writer);
            // SAFETY: plain system calls on this copy. It forks once more and ends, so the
            // one that stays has no parent here: nobody waits for it, and it isn't under
            // the agent's command in the process tree.
            unsafe {
                setsid();
                if fork() != 0 {
                    _exit(0);
                }
            }
            let_go(release);
            if let Some(gave_up) = left_alone(reader) {
                in_a_new_thread(|| to_the_end(gave_up));
            }
            // SAFETY: ends without running what this process had set to run at its end.
            unsafe { _exit(0) }
        }
        child => {
            // SAFETY: waits for the copy in between, which ends at once.
            unsafe { waitpid(child, std::ptr::null_mut(), 0) };
            Some(Witness(writer))
        }
    }
}

/// Run `f` in a thread started here, in the copy. On macOS a thread waits for others (a
/// channel's recv, thread::park) on a semaphore of its own, which the kernel doesn't copy
/// with the process: once `corral eval` had waited on its own, the copy's first wait on it
/// ended the copy, and the request's end was never recorded. A new thread makes its own.
/// Its stack is as large as a main thread's, since `f` was written to run in one.
fn in_a_new_thread(f: impl FnOnce() + Send) {
    std::thread::scope(|s| {
        // Joined here: a scope left to wait for its threads would wait on that semaphore.
        if let Ok(t) = std::thread::Builder::new().stack_size(8 << 20).spawn_scoped(s, f) {
            let _ = t.join();
        }
    });
}

/// Wait until `corral eval` ends or says it needn't be waited for: None when it recorded the
/// request, else whether it recorded that it stopped waiting.
fn left_alone(mut reader: PipeReader) -> Option<bool> {
    let mut word = [0u8; 1];
    match reader.read_exact(&mut word) {
        Ok(()) if word[0] == RECORDED => None,
        Ok(()) => Some(word[0] == GAVE_UP),
        Err(_) => Some(false),
    }
}

/// Let go of what belongs to `corral eval`: its input and outputs, which whoever runs the
/// agent reads until they close; what it was started with open, for the same reason (Rust
/// marks every file it opens itself as not to be inherited, so those are told apart); and
/// `release`.
fn let_go(release: &File) {
    if let Ok(null) = std::fs::OpenOptions::new().read(true).write(true).open("/dev/null") {
        for fd in 0..3 {
            // SAFETY: both descriptors are open.
            unsafe { dup2(null.as_raw_fd(), fd) };
        }
    }
    // /dev/fd lists the ones open, on Linux and on macOS.
    let open: Vec<i32> = std::fs::read_dir("/dev/fd")
        .map(|d| d.flatten().filter_map(|e| e.file_name().to_str()?.parse().ok()).filter(|fd| *fd > 2).collect())
        .unwrap_or_else(|_| (3..256).collect());
    for fd in open {
        // SAFETY: asks about a number that may not be open, and closes only one that is and
        // that no object of this process owns.
        unsafe {
            let flags = fcntl(fd, F_GETFD);
            if flags != -1 && flags & FD_CLOEXEC == 0 {
                close(fd);
            }
        }
    }
    // SAFETY: the copy never drops `release` (it leaves with _exit), so it's closed once.
    unsafe { close(release.as_raw_fd()) };
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use std::time::{Duration, Instant};

    fn within(limit: Duration, done: impl Fn() -> bool) -> bool {
        let end = Instant::now() + limit;
        while Instant::now() < end {
            if done() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        done()
    }

    /// Whether this is a process where only the test `name` runs: if not, runs it in one.
    /// The copy is made with fork, and the threads of the other tests, which start and end
    /// all the time, can leave it waiting for a lock forever. `corral eval` has none then.
    fn alone(name: &str) -> bool {
        const ALONE: &str = "CORRAL_TEST_ALONE";
        if std::env::var_os(ALONE).is_some() {
            return true;
        }
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", &format!("witness::tests::{name}"), "--test-threads", "1"]).env(ALONE, "1").output().unwrap();
        let said = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success() && said.contains("1 passed"), "{said}{}", String::from_utf8_lossy(&out.stderr));
        false
    }

    fn leave(dir: &Path, name: &str) -> (Option<Witness>, std::path::PathBuf) {
        let (said, held) = (dir.join(name), File::create(dir.join("lock")).unwrap());
        let file = said.clone();
        (stay(&held, move |gave_up| { let _ = std::fs::write(&file, if gave_up { "gave up" } else { "alone" }); }), said)
    }

    /// The copy acts only when nobody recorded the request, and knows which of the two
    /// happened: its `corral eval` stopped waiting, or was gone without a word.
    #[test]
    fn the_copy_acts_only_when_the_request_was_left_unrecorded() {
        if !alone("the_copy_acts_only_when_the_request_was_left_unrecorded") {
            return;
        }
        let dir = crate::testdir::Gone::empty(std::env::temp_dir().join(format!("corral-witness-{}", std::process::id())));
        let (w, recorded) = leave(&dir.0, "recorded");
        w.unwrap().recorded();
        let (w, gave_up) = leave(&dir.0, "gave_up");
        w.unwrap().gave_up();
        let (w, alone) = leave(&dir.0, "alone");
        assert!(!alone.exists());
        drop(w);
        let says = |p: &Path, what: &str| within(Duration::from_secs(10), || std::fs::read_to_string(p).is_ok_and(|t| t == what));
        assert!(says(&gave_up, "gave up") && says(&alone, "alone"));
        assert!(!recorded.exists());
    }

    /// The copy waits for threads of its own (crate::elsewhere lists folders with some) after
    /// the process it was copied from did, as `corral eval` does for code that can write.
    #[test]
    fn the_copy_can_wait_for_threads_after_a_wait_before_it() {
        if !alone("the_copy_can_wait_for_threads_after_a_wait_before_it") {
            return;
        }
        let wait = || crate::elsewhere::in_parallel(vec![1, 2], Instant::now() + Duration::from_secs(5), |n| {
            std::thread::sleep(Duration::from_millis(50));
            *n
        }).into_iter().filter_map(|(_, r)| r).sum::<i32>();
        assert_eq!(wait(), 3);
        let dir = crate::testdir::Gone::empty(std::env::temp_dir().join(format!("corral-witness-wait-{}", std::process::id())));
        let (held, said) = (File::create(dir.0.join("lock")).unwrap(), dir.0.join("said"));
        let file = said.clone();
        drop(stay(&held, move |_| { let _ = std::fs::write(&file, wait().to_string()); }));
        assert!(within(Duration::from_secs(10), || std::fs::read_to_string(&said).is_ok_and(|t| t == "3")), "the copy ended without a word");
    }
}
