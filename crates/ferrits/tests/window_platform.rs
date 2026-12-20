use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::io::Read;

fn bounded(command: &mut Command) -> Output {
    let mut child = command.stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped()).spawn().unwrap();
    let mut stdout = child.stdout.take().unwrap();
    let mut stderr = child.stderr.take().unwrap();
    let out = std::thread::spawn(move || { let mut bytes = Vec::new(); stdout.read_to_end(&mut bytes).unwrap(); bytes });
    let err = std::thread::spawn(move || { let mut bytes = Vec::new(); stderr.read_to_end(&mut bytes).unwrap(); bytes });
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(90);
    let mut timed_out = false;
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() { break status; }
        if std::time::Instant::now() >= deadline {
            timed_out = true;
            child.kill().unwrap();
            break child.wait().unwrap();
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    };
    let stdout = out.join().unwrap();
    let stderr = err.join().unwrap();
    assert!(!timed_out, "window process timed out\n{}\n{}", String::from_utf8_lossy(&stdout), String::from_utf8_lossy(&stderr));
    Output { status, stdout, stderr }
}

// Apple's AddressSanitizer has no leak checker and aborts on being asked for
// one, so a Mac runs the same programs with everything else it checks.
const ASAN_OPTIONS: &str =
    if cfg!(target_os = "macos") { "halt_on_error=1" } else { "detect_leaks=1:halt_on_error=1" };

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        // A counter as well as the clock: these tests run as threads of one
        // process, and under the gate's load two of them read the same
        // nanosecond and the second `create_dir` answered `File exists`.
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let path = std::env::temp_dir()
            .join(format!("ferrits-window-{}-{stamp}-{n}", std::process::id()));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).unwrap();
    }
}

fn success(output: Output) -> String {
    assert!(output.status.success(), "exit {:?}\n{}\n{}", output.status.code(),
        String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn native_window_ownership_and_event_lifetimes() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let scratch = Scratch::new();
    for sanitize in [false, true] {
        let executable = scratch.0.join(if sanitize { "sanitized" } else { "native" });
        let mut build = Command::new("clang");
        build.current_dir(&root).args(["-std=c23", "-O1", "-g", "-Wall", "-Wextra", "-Werror", "-UNDEBUG",
            "-Iruntime", "-Iruntime/vendor/sdl3/include", "tests/window/native.c", "runtime/window_sdl.c"]).args(ferrits::driver::sdl_libraries());
        if sanitize {
            build.args(["-fsanitize=address,undefined", "-fno-sanitize-recover=all", "-fno-omit-frame-pointer"]);
        }
        success(build.arg("-o").arg(&executable).output().unwrap());
        for (driver, arguments, expected) in [
            ("dummy", Vec::<&str>::new(), "native window ownership verified\n"),
            ("salama-unavailable-video-driver", vec!["--expect-init-failure"], "window init failure verified\n"),
        ] {
            let output = Command::new(&executable).args(arguments)
                .env("SDL_VIDEODRIVER", driver).env("SDL_AUDIODRIVER", "dummy")
                .env("ASAN_OPTIONS", ASAN_OPTIONS)
                .env("UBSAN_OPTIONS", "halt_on_error=1:print_stacktrace=1")
                .output().unwrap();
            assert_eq!(success(output), expected);
        }
    }
}

#[test]
fn raylib_uses_the_shared_window_owner() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let scratch = Scratch::new();
    let definitions = ["-DTSI_WINDOW_RAYLIB_TEST", "-DPLATFORM_DESKTOP_SDL", "-DUSING_SDL3_PROJECT",
        "-DGRAPHICS_API_OPENGL_33", "-D_GNU_SOURCE"];
    let mut objects = Vec::new();
    for source in ["rcore", "rshapes", "rtextures", "rtext"] {
        let object = scratch.0.join(format!("{source}.o"));
        success(Command::new("clang").current_dir(&root)
            .args(["-std=c23", "-O1", "-g", "-Iruntime/include", "-Ipackages/raylib/vendor/raylib", "-Iruntime/vendor/sdl3/include"])
            .args(definitions).arg("-c").arg(format!("packages/raylib/vendor/raylib/{source}.c"))
            .arg("-o").arg(&object).output().unwrap());
        objects.push(object);
    }
    let executable = scratch.0.join("raylib-coexistence");
    success(Command::new("clang").current_dir(&root)
        .args(["-std=c23", "-O1", "-g", "-Wall", "-Wextra", "-Werror", "-UNDEBUG",
            "-Iruntime", "-Iruntime/include", "-Ipackages/raylib/vendor/raylib", "-Iruntime/vendor/sdl3/include"])
        .args(definitions).args(["tests/window/native.c", "runtime/window_sdl.c"])
        .args(&objects).args(ferrits::driver::graphics_libraries()).arg("-lm")
        .arg("-o").arg(&executable).output().unwrap());
    // `offscreen` makes its GL context through EGL, which macOS does not
    // have. Every window here is created hidden, so Cocoa's driver gives the
    // same context with nothing on the screen.
    let video = if cfg!(target_os = "macos") { "cocoa" } else { "offscreen" };
    let output = Command::new(executable).arg("--raylib-coexistence")
        .env("SDL_VIDEODRIVER", video).env("SDL_AUDIODRIVER", "dummy")
        .output().unwrap();
    assert_eq!(success(output), "raylib window coexistence verified\n");
}

#[test]
fn typed_window_api_uses_the_runtime_loop() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let scratch = Scratch::new();
    for (mode, flags) in [
        ("normal", vec![]), ("rc", vec!["--rc-check"]),
        ("strict", vec!["--strict-f64"]), ("sanitize", vec!["--sanitize"]),
    ] {
        let executable = scratch.0.join(mode);
        success(Command::new(env!("CARGO_BIN_EXE_ferrits")).current_dir(&root)
            .arg("build").args(flags).arg("tests/window/api.ts")
            .arg("-o").arg(&executable).output().unwrap());
        let output = bounded(Command::new(&executable).env("SDL_VIDEODRIVER", "dummy"));
        assert_eq!(success(output), "typed window API verified\n");
    }
    let executable = scratch.0.join("unref");
    success(Command::new(env!("CARGO_BIN_EXE_ferrits")).current_dir(&root)
        .args(["build", "tests/window/unref.ts", "-o"]).arg(&executable).output().unwrap());
    let output = bounded(Command::new(executable).env("SDL_VIDEODRIVER", "dummy"));
    assert_eq!(success(output), "unreferenced window does not hold the loop\n");
}

#[test]
fn typed_window_reads_cancel_without_consuming_events() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let scratch = Scratch::new();
    for (mode, flags) in [
        ("normal", vec![]), ("rc", vec!["--rc-check"]),
        ("strict", vec!["-O0", "--strict-f64"]), ("sanitize", vec!["--sanitize"]),
    ] {
        let executable = scratch.0.join(mode);
        success(Command::new(env!("CARGO_BIN_EXE_ferrits")).current_dir(&root)
            .arg("build").args(flags).arg("tests/window/cancel.ts")
            .arg("-o").arg(&executable).output().unwrap());
        let output = bounded(Command::new(executable).env("SDL_VIDEODRIVER", "dummy"));
        assert_eq!(success(output), "window cancellation: ok\n");
    }
}

#[test]
fn typed_window_frames_share_the_runtime_scheduler() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let scratch = Scratch::new();
    for (mode, flags) in [
        ("normal", vec![]), ("rc", vec!["--rc-check"]),
        ("strict", vec!["-O0", "--strict-f64"]), ("sanitize", vec!["--sanitize"]),
    ] {
        let executable = scratch.0.join(mode);
        success(Command::new(env!("CARGO_BIN_EXE_ferrits")).current_dir(&root)
            .arg("build").args(flags).arg("tests/window/frames.ts")
            .arg("-o").arg(&executable).output().unwrap());
        let output = bounded(Command::new(executable).env("SDL_VIDEODRIVER", "dummy"));
        assert_eq!(success(output), "window frames: ok\n");
    }
    let executable = scratch.0.join("unref");
    success(Command::new(env!("CARGO_BIN_EXE_ferrits")).current_dir(&root)
        .args(["build", "--rc-check", "tests/window/frame_unref.ts", "-o"])
        .arg(&executable).output().unwrap());
    let output = bounded(Command::new(executable).env("SDL_VIDEODRIVER", "dummy"));
    assert_eq!(success(output), "unreferenced window frame does not hold the loop\n");
}

#[test]
fn window_close_settles_reads_before_signal_finalizers() {
    use ferrits::runtime::objects::{base_cflags, runtime_objects};
    use ferrits::runtime::pack::vendor_include;
    use ferrits::toolchain::Toolchain;

    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let scratch = Scratch::new();
    let tc = Toolchain::select(None);
    for sanitize in [false, true] {
        let mut flags = base_cflags("-O1");
        flags.push("-DTS_RC_CHECK".into());
        let sanitizers: &[&str] = if sanitize {
            &["-fsanitize=address,undefined", "-fno-sanitize-recover=all", "-fno-omit-frame-pointer", "-g"]
        } else { &[] };
        flags.extend(sanitizers.iter().map(|flag| (*flag).to_string()));
        let objects = runtime_objects(&flags, "-O1", sanitize, sanitizers, false, false, None, &tc);
        let executable = scratch.0.join(if sanitize { "finalizer-sanitized" } else { "finalizer" });
        let (compiler, arguments) = tc.cc.split_first().unwrap();
        success(Command::new(compiler).args(arguments).current_dir(&root)
            .args(&flags).args(vendor_include()).arg("-Iruntime")
            .arg("tests/window/cancel_finalizer.c").args(objects)
            .args(ferrits::driver::sdl_libraries()).arg("-lm")
            .arg(if cfg!(target_os = "macos") { "-lc++" } else { "-lstdc++" })
            .arg("-o").arg(&executable).output().unwrap());
        let output = bounded(Command::new(executable).env("SDL_VIDEODRIVER", "dummy")
            .env("ASAN_OPTIONS", ASAN_OPTIONS)
            .env("UBSAN_OPTIONS", "halt_on_error=1:print_stacktrace=1"));
        assert_eq!(success(output), "window cancellation finalizers verified\n");
    }
}

#[test]
fn typed_window_events_preserve_sdl_payloads() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let scratch = Scratch::new();
    let library = scratch.0.join("events.so");
    success(Command::new("clang").current_dir(&root)
        .args(["-std=c23", "-O1", "-shared", "-fPIC", "-Wall", "-Wextra", "-Werror",
            "-Iruntime/vendor/sdl3/include", "tests/window/events.c"]).args(ferrits::driver::sdl_libraries())
        .arg("-o").arg(&library).output().unwrap());
    for (mode, flags) in [
        ("normal", vec![]), ("rc", vec!["--rc-check"]),
        ("strict", vec!["--strict-f64"]), ("sanitize", vec!["--sanitize"]),
    ] {
        let executable = scratch.0.join(mode);
        success(Command::new(env!("CARGO_BIN_EXE_ferrits")).current_dir(&root)
            .arg("build").args(flags).arg("tests/window/events.ts")
            .arg("-o").arg(&executable).output().unwrap());
        let output = bounded(Command::new(&executable).env("SDL_VIDEODRIVER", "dummy")
            .env("FERRITS_WINDOW_TEST_LIBRARY", &library));
        assert_eq!(success(output), "typed window events verified\n");
    }
}

#[test]
fn typed_window_calls_survive_sdl_reentry() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let scratch = Scratch::new();
    let library = scratch.0.join("reentrant.so");
    success(Command::new("clang").current_dir(&root)
        .args(["-std=c23", "-O1", "-shared", "-fPIC", "-Wall", "-Wextra", "-Werror",
            "-Iruntime/vendor/sdl3/include", "tests/window/reentrant.c"]).args(ferrits::driver::sdl_libraries())
        .arg("-o").arg(&library).output().unwrap());
    for (mode, flags) in [
        ("normal", vec![]), ("rc", vec!["--rc-check"]),
        ("sanitize", vec!["--sanitize"]),
    ] {
        let executable = scratch.0.join(mode);
        success(Command::new(env!("CARGO_BIN_EXE_ferrits")).current_dir(&root)
            .arg("build").args(flags).arg("tests/window/reentrant.ts")
            .arg("-o").arg(&executable).output().unwrap());
        let output = bounded(Command::new(&executable).env("SDL_VIDEODRIVER", "dummy")
            .env("FERRITS_WINDOW_TEST_LIBRARY", &library));
        assert_eq!(success(output), "reentrant window lifetime verified\n");
    }
}
