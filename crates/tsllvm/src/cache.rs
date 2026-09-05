//! Where build artifacts live, how long each kind is kept, and the locks a
//! builder takes over them.

use std::path::{Path, PathBuf};

use crate::fail;

/// Where build artifacts live, which is deliberately not the temporary
/// directory.
///
/// It used to be `std::env::temp_dir()`. On this machine that is `/tmp`, and
/// `/tmp` is a tmpfs: the object cache was held in RAM, it reached 12 GB
/// across 5,592 entries in a day, and a reboot wiped it so every session paid
/// the cold build again. Both halves of that are wrong, and a cache that
/// cannot survive a reboot is not a cache.
///
/// So it goes where a cache goes, which is the same place cargo, ccache and
/// everything else put one. `TSLLVM_CACHE_DIR` overrides it, then
/// `XDG_CACHE_HOME`, then `~/.cache`; the temporary directory is only the
/// answer when there is no home to put it in.
pub fn cache_root() -> PathBuf {
    if let Some(d) = std::env::var_os("TSLLVM_CACHE_DIR") {
        return PathBuf::from(d);
    }
    if let Some(d) = std::env::var_os("XDG_CACHE_HOME")
        && !d.is_empty()
    {
        return PathBuf::from(d).join("tsllvm");
    }
    if let Some(h) = std::env::var_os("HOME")
        && !h.is_empty()
    {
        return PathBuf::from(h).join(".cache").join("tsllvm");
    }
    std::env::temp_dir().join("tsllvm")
}

/// The per-compile scratch, which holds the `.ll` on its way to clang.
///
/// Removed by `drop_scratch` when the build finishes, and swept by age on the
/// way in for the runs that did not get there: `fail` exits the process, so
/// nothing unwinds and no destructor gets to tidy up. Not sweeping was worth
/// 77,284 abandoned directories in `/tmp`.
pub fn scratch_dir() -> PathBuf {
    let root = cache_root().join("build");
    sweep_stale(&root, std::time::Duration::from_secs(3600));
    let dir = root.join(format!("{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    if let Err(e) = std::fs::create_dir_all(&dir) {
        fail(&format!("creating {}: {e}", dir.display()));
    }
    dir
}

pub fn drop_scratch(dir: &Path) {
    let _ = std::fs::remove_dir_all(dir);
}

/// How long a program object nobody has asked for is kept.
pub const MODULE_STALE: std::time::Duration = std::time::Duration::from_secs(3600);

/// How long a runtime archive nobody has asked for is kept.
///
/// Longer than the objects it was made of, because it is what a build answers
/// from and rebuilding one is 16 seconds. Long enough to cover a week away
/// from a branch and short enough that a directory of 55 MB archives does not
/// become the largest thing on the disk, which unswept it did: 64 GB.
pub const ARCHIVE_STALE: std::time::Duration = std::time::Duration::from_secs(7 * 24 * 3600);

/// Say that something in a cache is still wanted.
///
/// Every sweep here goes by age and a hit reads without writing, so what a
/// build has answered from all week is otherwise exactly what looks abandoned.
pub fn touch(path: &Path) {
    // Read rather than write: this is a directory as often as a file, and a
    // directory cannot be opened for writing.
    if let Ok(f) = std::fs::File::open(path) {
        let times = std::fs::FileTimes::new().set_modified(std::time::SystemTime::now());
        let _ = f.set_times(times);
    }
}

// ---------------------------------------------------------------- the locks
//
// One builder at a time across processes, for the object cache and for the
// unpacked runtime. `create_dir` is the primitive because it either creates or
// fails with no window between the two, and it needs nothing this project
// forbids.
//
// What it cannot say on its own is whether the holder is still there. A run
// that is interrupted -- a Ctrl-C in a gate, a worktree cancelled, an OOM kill
// -- leaves the directory behind with nobody coming back for it, and every
// later build in every worktree then waited out the whole cap for a process
// that had already gone. Two worktrees share these keys by design: the
// vendored tree is the same 449 objects either side, and sharing the work is
// the point.
//
// So the holder says so, once a second, from a thread of its own. A waiter
// that sees nothing for `LOCK_STALE` takes the lock over. A process that is
// killed stops saying it in the same instant, whatever signal took it, because
// the thread goes with the process.

/// How long a lock may go unmentioned before a waiter treats it as abandoned.
///
/// Comfortably longer than the gap between two heartbeats and shorter than
/// anything a person will sit through. It is not a bound on the work: a holder
/// that is alive keeps saying so however long it takes.
const LOCK_STALE: std::time::Duration = std::time::Duration::from_secs(10);

/// The heartbeat a lock's holder keeps. Dropping it stops the thread; the
/// process ending stops it too, which is the case this exists for.
pub struct Heartbeat {
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl Heartbeat {
    pub fn start(lock: &Path) -> Heartbeat {
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let beat = lock.join("beat");
        let flag = std::sync::Arc::clone(&stop);
        // Written once here as well, so a waiter that looks between the
        // `create_dir` and the first tick sees a fresh lock rather than a
        // missing heartbeat.
        let _ = std::fs::write(&beat, b"");
        std::thread::spawn(move || {
            while !flag.load(std::sync::atomic::Ordering::Relaxed) {
                std::thread::sleep(std::time::Duration::from_secs(1));
                if std::fs::write(&beat, b"").is_err() {
                    return;
                }
            }
        });
        Heartbeat { stop }
    }
}

impl Drop for Heartbeat {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

/// Whether this lock's holder has said anything recently.
///
/// A lock with no heartbeat in it yet is one created microseconds ago, so the
/// directory's own age answers for it until the first tick lands.
fn lock_fresh(lock: &Path) -> bool {
    let age = |p: PathBuf| {
        std::fs::metadata(p)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
    };
    match age(lock.join("beat")) {
        Some(d) => d < LOCK_STALE,
        None => age(lock.to_path_buf()).is_none_or(|d| d < LOCK_STALE),
    }
}

/// Take a lock whose holder has gone, so that the caller does the work rather
/// than waiting for a process that will never finish.
pub fn lock_steal(lock: &Path) -> Option<Heartbeat> {
    if lock_fresh(lock) {
        return None;
    }
    let _ = std::fs::remove_dir_all(lock);
    std::fs::create_dir(lock).ok().map(|()| Heartbeat::start(lock))
}

/// Anything under `dir` older than `age`, removed.
///
/// This is what collects a staging directory whose build lost the rename race
/// and a scratch directory whose build died. Both are named by process id, and
/// a pid is reused, so age rather than liveness is what decides.
pub fn sweep_stale(dir: &Path, age: std::time::Duration) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let now = std::time::SystemTime::now();
    for e in entries.flatten() {
        let Ok(meta) = e.metadata() else { continue };
        let Ok(modified) = meta.modified() else { continue };
        if now.duration_since(modified).is_ok_and(|d| d > age) {
            if meta.is_dir() {
                let _ = std::fs::remove_dir_all(e.path());
            } else {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }
}
