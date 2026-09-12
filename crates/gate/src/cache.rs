//! What the gate remembers between runs, addressed by content.
//!
//! Three kinds of thing are worth keeping. What node or tsc said about a
//! source file, which depends on the engine and the file and on nothing this
//! repository changes from one commit to the next. What a compiled program
//! printed, keyed on the bytes of the program itself, so a compiler change
//! that leaves a program's binary identical leaves its result known. And the
//! binary, keyed on the compiler and the source, so a run repeated against the
//! same compiler pays no link. Every key is a hash of everything the answer
//! depends on; there is no invalidation because there is nothing to
//! invalidate.
//!
//! Entries are swept by age on the way in, so the store is bounded by how
//! much this machine does in a day or two rather than by everything it has
//! ever done.

use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use crate::proc::Output;

pub struct Cache {
    root: PathBuf,
}

/// A key is a 64-bit hash of everything an answer depends on, which is the
/// same hash the compiler keys its own object cache on. Two seeds, so a
/// collision has to happen twice.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Key(pub u64, pub u64);

impl Key {
    pub fn of<T: Hash + ?Sized>(t: &T) -> Key {
        let mut a = std::collections::hash_map::DefaultHasher::new();
        t.hash(&mut a);
        let mut b = std::collections::hash_map::DefaultHasher::new();
        0x9e37_79b9_7f4a_7c15_u64.hash(&mut b);
        t.hash(&mut b);
        Key(a.finish(), b.finish())
    }

    pub fn hex(self) -> String {
        format!("{:016x}{:016x}", self.0, self.1)
    }
}

/// The 64-bit hash of some bytes, for the parts of a key that are contents.
pub fn hash_bytes(bytes: &[u8]) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    bytes.hash(&mut h);
    h.finish()
}

pub fn hash_file(path: &Path) -> Option<u64> {
    std::fs::read(path).ok().map(|b| hash_bytes(&b))
}

pub fn execution_context(root: &Path) -> Key {
    let boot = std::fs::read("/proc/sys/kernel/random/boot_id").ok().or_else(|| {
        if !cfg!(target_os = "macos") {
            return None;
        }
        let out = std::process::Command::new("/usr/sbin/sysctl")
            .args(["-n", "kern.boottime"]).output().ok()?;
        out.status.success().then_some(out.stdout)
    }).unwrap_or_else(|| {
        SystemTime::now().duration_since(SystemTime::UNIX_EPOCH)
            .unwrap_or_default().as_nanos().to_le_bytes().to_vec()
    });
    let mut env: Vec<_> = std::env::vars_os().collect();
    env.sort();
    Key::of(&(root, boot, env, std::thread::available_parallelism().ok()))
}

impl Cache {
    pub fn open(root: PathBuf) -> Cache {
        if let Err(e) = std::fs::create_dir_all(&root) {
            crate::fatal(&format!("creating {}: {e}", root.display()));
        }
        Cache { root }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn path(&self, kind: &str, key: Key) -> PathBuf {
        let hex = key.hex();
        self.root.join(kind).join(&hex[..2]).join(&hex[2..])
    }

    pub fn get(&self, kind: &str, key: Key) -> Option<Vec<u8>> {
        let p = self.path(kind, key);
        let bytes = std::fs::read(&p).ok()?;
        touch(&p);
        Some(bytes)
    }

    /// Written beside and renamed in, so a reader never sees half of one.
    pub fn put(&self, kind: &str, key: Key, bytes: &[u8]) {
        let p = self.path(kind, key);
        if let Some(d) = p.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        let staging = p.with_extension(format!("{}.tmp", std::process::id()));
        if std::fs::write(&staging, bytes).is_ok() && std::fs::rename(&staging, &p).is_err() {
            let _ = std::fs::remove_file(&staging);
        }
    }

    /// A file the cache holds under the key, for an executable: the caller
    /// moves it in with `keep`, and gets the path back with `find`.
    pub fn find(&self, kind: &str, key: Key) -> Option<PathBuf> {
        let p = self.path(kind, key);
        if p.is_file() {
            touch(&p);
            Some(p)
        } else {
            None
        }
    }

    pub fn keep(&self, kind: &str, key: Key, from: &Path) -> PathBuf {
        let p = self.path(kind, key);
        if let Some(d) = p.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        if std::fs::rename(from, &p).is_err() {
            // Across file systems, or a race with another run keeping the
            // same bytes: copy, and if that fails too the caller's copy
            // still stands.
            if std::fs::copy(from, &p).is_err() {
                return from.to_path_buf();
            }
            let _ = std::fs::remove_file(from);
        }
        p
    }

    /// Removes what nobody has wanted for `age`, one kind at a time.
    pub fn sweep(&self, kind: &str, age: Duration) {
        let root = self.root.join(kind);
        let Ok(shards) = std::fs::read_dir(&root) else { return };
        let now = SystemTime::now();
        for shard in shards.flatten() {
            let Ok(entries) = std::fs::read_dir(shard.path()) else { continue };
            for e in entries.flatten() {
                let stale = e
                    .metadata()
                    .and_then(|m| m.modified())
                    .ok()
                    .and_then(|t| now.duration_since(t).ok())
                    .is_some_and(|d| d > age);
                if stale {
                    let _ = std::fs::remove_file(e.path());
                }
            }
        }
    }

    /// Size and count, for `gate cache`.
    pub fn stats(&self) -> Vec<(String, usize, u64)> {
        let mut out = Vec::new();
        let Ok(kinds) = std::fs::read_dir(&self.root) else { return out };
        let mut kinds: Vec<_> = kinds.flatten().collect();
        kinds.sort_by_key(|e| e.file_name());
        for kind in kinds {
            if !kind.path().is_dir() {
                continue;
            }
            let mut n = 0usize;
            let mut bytes = 0u64;
            walk(&kind.path(), &mut |m| {
                n += 1;
                bytes += m;
            });
            out.push((kind.file_name().to_string_lossy().into_owned(), n, bytes));
        }
        out
    }

    pub fn clear(&self) {
        let _ = std::fs::remove_dir_all(&self.root);
        let _ = std::fs::create_dir_all(&self.root);
    }
}

fn walk(dir: &Path, f: &mut dyn FnMut(u64)) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for e in entries.flatten() {
        let p = e.path();
        if p.is_dir() {
            walk(&p, f);
        } else if let Ok(m) = e.metadata() {
            f(m.len());
        }
    }
}

/// Marks an entry as wanted now, so the sweep keeps it. Opened read-only:
/// the owner may set the times through any descriptor, and a descriptor
/// open for writing on a binary is one a concurrent fork inherits, which is
/// `Text file busy` when the binary is then executed.
fn touch(p: &Path) {
    let _ = std::fs::File::open(p).and_then(|f| f.set_modified(SystemTime::now()));
}

// ---------------------------------------------------------- stored outputs
//
// A process's result, as bytes: the status line, then the two streams with
// their lengths in front. Nothing here is JSON because the streams are
// arbitrary bytes and the point of the comparison is that they stay so.

pub fn encode_output(o: &Output) -> Vec<u8> {
    let mut v = Vec::with_capacity(32 + o.stdout.len() + o.stderr.len());
    v.extend_from_slice(b"gate1\n");
    let status = o.status.map_or(-1, i64::from);
    let signal = o.signal.map_or(-1, i64::from);
    let line = format!("{status} {signal} {} {}\n", u8::from(o.timed_out), o.elapsed.as_micros());
    v.extend_from_slice(line.as_bytes());
    v.extend_from_slice(&(o.stdout.len() as u64).to_le_bytes());
    v.extend_from_slice(&o.stdout);
    v.extend_from_slice(&(o.stderr.len() as u64).to_le_bytes());
    v.extend_from_slice(&o.stderr);
    v
}

pub fn decode_output(bytes: &[u8]) -> Option<Output> {
    let rest = bytes.strip_prefix(b"gate1\n")?;
    let nl = rest.iter().position(|&b| b == b'\n')?;
    let line = std::str::from_utf8(&rest[..nl]).ok()?;
    let mut parts = line.split(' ');
    let status: i64 = parts.next()?.parse().ok()?;
    let signal: i64 = parts.next()?.parse().ok()?;
    let timed_out: u8 = parts.next()?.parse().ok()?;
    let micros: u64 = parts.next()?.parse().ok()?;
    let mut rest = &rest[nl + 1..];
    let take = |rest: &mut &[u8]| -> Option<Vec<u8>> {
        let len = u64::from_le_bytes(rest.get(..8)?.try_into().ok()?) as usize;
        let body = rest.get(8..8 + len)?.to_vec();
        *rest = &rest[8 + len..];
        Some(body)
    };
    let stdout = take(&mut rest)?;
    let stderr = take(&mut rest)?;
    Some(Output {
        status: i32::try_from(status).ok().filter(|_| status >= 0),
        signal: i32::try_from(signal).ok().filter(|_| signal >= 0),
        stdout,
        stderr,
        timed_out: timed_out == 1,
        elapsed: Duration::from_micros(micros),
    })
}
