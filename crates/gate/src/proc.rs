//! Running a process with a wall-clock limit and keeping what it wrote.
//!
//! A hang is a failure rather than a hang: every process the gate starts is
//! under a limit, and one that reaches it is killed and reported as timed out.
//! On Unix each check owns a process group, so a timeout also stops its browser
//! and other descendants that remain in that group.
//! Output is captured to a file rather than a pipe, for two reasons. A program
//! that writes more than a pipe holds blocks until somebody reads, and reading
//! two pipes at once needs a thread each; and a comparison against node is of
//! stdout and stderr *interleaved in the order the program wrote them*, which
//! is what one file descriptor held by both streams gives and two pipes do
//! not.

use std::fs::File;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// What a process did, once it is gone.
#[derive(Clone, Debug, Default)]
pub struct Output {
    /// The exit status, or `None` where a signal took it or the limit did.
    pub status: Option<i32>,
    /// The signal that killed it, where one did. `9` after a timeout.
    pub signal: Option<i32>,
    pub stdout: Vec<u8>,
    /// Empty under `Capture::Merged`, where it is in `stdout` in order.
    pub stderr: Vec<u8>,
    pub timed_out: bool,
    pub elapsed: Duration,
}

impl Output {
    pub fn ok(&self) -> bool {
        self.status == Some(0)
    }

    /// The status as a shell would report it: the code, or 128 plus the
    /// signal, which is what the scripts this replaces compared.
    pub fn shell_status(&self) -> i32 {
        match (self.status, self.signal) {
            (Some(c), _) => c,
            (None, Some(s)) => 128 + s,
            (None, None) => 1,
        }
    }

    pub fn stdout_str(&self) -> String {
        String::from_utf8_lossy(&self.stdout).into_owned()
    }

    pub fn stderr_str(&self) -> String {
        String::from_utf8_lossy(&self.stderr).into_owned()
    }

    /// Whichever stream has something in it, for a message.
    pub fn first_line(&self) -> String {
        let text = if self.stderr.is_empty() { self.stdout_str() } else { self.stderr_str() };
        text.lines().next().unwrap_or("").to_string()
    }
}

/// Where the two streams go.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Capture {
    /// One file for both, in write order. What `2>&1` gives.
    Merged,
    /// Two files.
    Split,
}

/// What the process reads.
pub enum Stdin<'a> {
    Null,
    Bytes(&'a [u8]),
}

static SEQ: AtomicU64 = AtomicU64::new(0);

/// A scratch directory every process's capture files land in, removed when
/// the run is over.
pub struct Scratch {
    pub dir: PathBuf,
}

impl Scratch {
    pub fn new(dir: PathBuf) -> Scratch {
        let _ = std::fs::remove_dir_all(&dir);
        if let Err(e) = std::fs::create_dir_all(&dir) {
            crate::fatal(&format!("creating {}: {e}", dir.display()));
        }
        Scratch { dir }
    }

    /// A fresh path nothing else in this run will use.
    pub fn path(&self, hint: &str) -> PathBuf {
        let n = SEQ.fetch_add(1, Ordering::Relaxed);
        self.dir.join(format!("{n}-{hint}"))
    }

    /// A fresh directory.
    pub fn dir(&self, hint: &str) -> PathBuf {
        let d = self.path(hint);
        if let Err(e) = std::fs::create_dir_all(&d) {
            crate::fatal(&format!("creating {}: {e}", d.display()));
        }
        d
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Runs the command to completion or to the limit.
pub fn run(
    scratch: &Scratch,
    cmd: &mut Command,
    stdin: Stdin<'_>,
    capture: Capture,
    timeout: Duration,
) -> Output {
    let out_path = scratch.path("out");
    let err_path = scratch.path("err");
    let in_path = scratch.path("in");
    let out_file = match File::create(&out_path) {
        Ok(f) => f,
        Err(e) => crate::fatal(&format!("creating {}: {e}", out_path.display())),
    };
    match capture {
        Capture::Merged => {
            let dup = match out_file.try_clone() {
                Ok(f) => f,
                Err(e) => crate::fatal(&format!("cloning a capture file: {e}")),
            };
            cmd.stdout(Stdio::from(out_file)).stderr(Stdio::from(dup));
        }
        Capture::Split => {
            let err_file = match File::create(&err_path) {
                Ok(f) => f,
                Err(e) => crate::fatal(&format!("creating {}: {e}", err_path.display())),
            };
            cmd.stdout(Stdio::from(out_file)).stderr(Stdio::from(err_file));
        }
    }
    match stdin {
        Stdin::Null => {
            cmd.stdin(Stdio::null());
        }
        Stdin::Bytes(b) => {
            if let Err(e) = std::fs::write(&in_path, b) {
                crate::fatal(&format!("writing {}: {e}", in_path.display()));
            }
            cmd.stdin(Stdio::from(open(&in_path)));
        }
    }

    let started = Instant::now();
    let mut output = Output::default();
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt as _;
        cmd.process_group(0);
    }
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            output.stderr = format!("could not start {:?}: {e}", cmd.get_program()).into_bytes();
            output.status = Some(127);
            output.elapsed = started.elapsed();
            return output;
        }
    };
    // Polled rather than waited on, because `std` has no wait with a limit.
    // The interval starts small so a program that is over in a millisecond
    // is not charged twenty of waiting, and grows so a long one is not
    // charged a busy loop.
    let mut nap = Duration::from_micros(200);
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break Some(s),
            Ok(None) => {}
            Err(e) => crate::fatal(&format!("waiting for a process: {e}")),
        }
        if started.elapsed() >= timeout {
            #[cfg(unix)]
            let _ = rustix::process::kill_process_group(
                rustix::process::Pid::from_child(&child), rustix::process::Signal::KILL,
            );
            #[cfg(not(unix))]
            let _ = child.kill();
            let _ = child.wait();
            output.timed_out = true;
            break None;
        }
        std::thread::sleep(nap);
        nap = (nap * 2).min(Duration::from_millis(10));
    };
    output.elapsed = started.elapsed();
    if let Some(s) = status {
        output.status = s.code();
        output.signal = signal_of(s);
    } else {
        output.signal = Some(9);
    }
    output.stdout = read_all(&out_path);
    if capture == Capture::Split {
        output.stderr = read_all(&err_path);
    }
    let _ = std::fs::remove_file(&out_path);
    let _ = std::fs::remove_file(&err_path);
    let _ = std::fs::remove_file(&in_path);
    output
}

/// The command to run, with its stdio still unset.
pub fn command(program: impl AsRef<std::ffi::OsStr>) -> Command {
    Command::new(program)
}

fn open(p: &Path) -> File {
    match File::open(p) {
        Ok(f) => f,
        Err(e) => crate::fatal(&format!("opening {}: {e}", p.display())),
    }
}

fn read_all(p: &Path) -> Vec<u8> {
    let mut v = Vec::new();
    if let Ok(mut f) = File::open(p) {
        let _ = f.read_to_end(&mut v);
    }
    v
}

#[cfg(unix)]
fn signal_of(s: std::process::ExitStatus) -> Option<i32> {
    use std::os::unix::process::ExitStatusExt as _;
    s.signal()
}

#[cfg(not(unix))]
fn signal_of(_: std::process::ExitStatus) -> Option<i32> {
    None
}

/// Runs a command whose output is for the person, not for a comparison:
/// `cargo build`, a script. Streams to the terminal, returns whether it
/// succeeded.
pub fn stream(cmd: &mut Command) -> bool {
    match cmd.status() {
        Ok(s) => s.success(),
        Err(e) => {
            eprintln!("could not start {:?}: {e}", cmd.get_program());
            false
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};

    fn helper(role: &str, address: &str) -> Command {
        let mut cmd = Command::new(std::env::current_exe().unwrap());
        cmd.args(["--exact", "proc::tests::timeout_helper", "--nocapture"])
            .env("FERRITS_GATE_TIMEOUT_HELPER", role)
            .env("FERRITS_GATE_TIMEOUT_ADDRESS", address)
            .stdout(Stdio::null()).stderr(Stdio::null());
        cmd
    }

    #[test]
    fn timeout_helper() {
        let Ok(role) = std::env::var("FERRITS_GATE_TIMEOUT_HELPER") else { return };
        let address = std::env::var("FERRITS_GATE_TIMEOUT_ADDRESS").unwrap();
        if role == "parent" {
            assert!(helper("child", &address).spawn().unwrap().wait().unwrap().success());
        } else {
            let mut connection = TcpStream::connect(address).unwrap();
            connection.write_all(&[1]).unwrap();
            let mut byte = [0];
            assert_eq!(connection.read(&mut byte).unwrap(), 0);
        }
    }

    #[test]
    fn timeout_stops_descendants_and_preserves_other_processes() {
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("ferrits-gate-timeout-{}-{stamp}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let scratch = Scratch { dir };
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let mut other = helper("child", &address).spawn().unwrap();
        let (mut other_connection, _) = listener.accept().unwrap();
        other_connection.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let mut byte = [0];
        other_connection.read_exact(&mut byte).unwrap();
        assert_eq!(byte, [1]);

        let output = run(&scratch, &mut helper("parent", &address), Stdin::Null, Capture::Split, Duration::from_secs(1));
        listener.set_nonblocking(true).unwrap();
        let (mut connection, _) = listener.accept().unwrap();
        connection.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        connection.read_exact(&mut byte).unwrap();
        let stopped = connection.read(&mut byte);
        drop(connection);
        let other_alive = other.try_wait().unwrap().is_none();
        drop(other_connection);
        assert!(other.wait().unwrap().success());
        assert!(output.timed_out);
        assert_eq!(output.signal, Some(9));
        assert_eq!(stopped.unwrap(), 0);
        assert!(other_alive);
    }
}
