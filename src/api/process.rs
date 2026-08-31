//! The `process` global, which is not an import and is also a module.
//!
//! Three members carry a namespace of their own -- `process.hrtime.bigint`
//! and `process.memoryUsage.rss` -- and those are surfaces named for the whole
//! path, exactly as `util.types` is. Nothing about the lookup knows they are
//! nested.

use super::*;

members! {
    "process" {
        opt0 exit(Num) -> Never = Lower::Rt("ts_exit", &[AtOr(0, Lit::F64(0.0))]);
        fn cwd() -> Str = Lower::Rt("ts_cwd", &[]);
        fn chdir(Str) -> Void = Lower::Rt("ts_chdir", &[At(0)]);
        // `SIGABRT` rather than a non-zero exit, so that what a core dump names
        // is the process that failed.
        fn abort() -> Never = Lower::Rt("ts_abort", &[]);
        fn uptime() -> Num = Lower::Rt("ts_process_uptime", &[]);

        prop argv() -> [Str] = Lower::Value("ts_argv");
        // The name the program was invoked by, which is not the path it
        // resolved to: `execPath` is that one.
        prop argv0() -> Str = Lower::Rt("ts_argv0", &[]);
        // Node's own is the flags given to the node binary, and a compiled
        // program has none: everything on the command line is its own and is
        // already in `argv`.
        prop execArgv() -> [Str] = Lower::Rt("ts_exec_argv", &[]);
        prop execPath() -> Str = Lower::Rt("ts_exec_path", &[]);
        // node types this `Record<string, string | undefined>`, and it is an
        // object: `Object.keys(process.env)` answers its names and a missing
        // one reads back `undefined`. A `Map` answered neither.
        prop env() -> (Record<Str>) = Lower::Value("ts_env");
        // Both are settled by what this is being compiled for, so the read is
        // the value: there is no call and no relocation left. `os.platform()`
        // and `os.arch()` answer the same two through the runtime, because a
        // call is a call whatever it returns.
        #[cfg(target_os = "linux")]
        prop platform() -> Str = Lower::Const(S("linux"));
        #[cfg(target_os = "macos")]
        prop platform() -> Str = Lower::Const(S("darwin"));
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        prop platform() -> Str = Lower::Value("ts_platform");

        #[cfg(target_arch = "x86_64")]
        prop arch() -> Str = Lower::Const(S("x64"));
        #[cfg(target_arch = "aarch64")]
        prop arch() -> Str = Lower::Const(S("arm64"));
        #[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
        prop arch() -> Str = Lower::Rt("ts_os_arch", &[]);
        prop pid() -> Num = Lower::Rt("ts_pid", &[]);
        prop ppid() -> Num = Lower::Rt("ts_ppid", &[]);
        prop title() -> Str = Lower::Rt("ts_title", &[]);
        set title(Str) -> Void = Lower::Rt("ts_set_title", &[At(0)]);

        // `process.version` is this compiler's, and `process.versions` carries
        // `node` beside `tsllvm`. The `node` key is a claim about the API
        // surface rather than about which binary is running, which is how bun
        // and deno both answer it, and it is the version `mise.toml` pins so
        // that the claim and the gate cannot drift.
        //
        // It used to be absent, on the reasoning that a program asking whether
        // it is under node deserves the truth. What that produced was worse:
        // every cross-runtime library fell past its bun, deno and node
        // branches into the browser one, which is the surface this compiler
        // supports least. `examples/conformance/versions.ts` pins both halves.
        prop version() -> Str = Lower::Rt("ts_version", &[]);
        prop versions() -> (Record<Str>) = Lower::Rt("ts_versions", &[]);

        // The status the process ends with where nothing calls `exit`. Read
        // and written, which is two members sharing a name: `emit.rs` returns
        // it from `main` only in a program that sets it, so nothing else pays
        // for the read.
        prop exitCode() -> (Opt<Num>) = Lower::Rt("ts_exit_code", &[]);
        set exitCode(Num) -> Void = Lower::Rt("ts_set_exit_code", &[At(0)]);

        // The standard descriptors, as the stream objects node exposes rather
        // than as three helpers writing to a fixed number. `console.log`
        // writes through the same object and the same buffer, which is what
        // keeps a program that mixes the two in the order it wrote them.
        prop stdout() -> Stdio = Lower::Rt("ts_stdio", &[Const(F(1.0))]);
        prop stderr() -> Stdio = Lower::Rt("ts_stdio", &[Const(F(2.0))]);
        prop stdin() -> Stdio = Lower::Rt("ts_stdio", &[Const(F(0.0))]);

        // The queue node drains before the microtask queue, which is why it is
        // not `queueMicrotask` under another name: a tick queued from a tick
        // joins the same drain, and both run before any promise reaction.
        fn nextTick((Fn() -> Void)) -> Void =
            Lower::Custom(crate::build::lower::process::next_tick);

        fn getuid() -> Num = Lower::Rt("ts_getuid", &[]);
        fn geteuid() -> Num = Lower::Rt("ts_geteuid", &[]);
        fn getgid() -> Num = Lower::Rt("ts_getgid", &[]);
        fn getegid() -> Num = Lower::Rt("ts_getegid", &[]);
        fn getgroups() -> [Num] = Lower::Rt("ts_getgroups", &[]);
        // Reading is a set of what was already there: there is no syscall that
        // only reads, so whether an argument was written has to reach the
        // helper.
        opt0 umask(Num) -> Num = Lower::Rt("ts_umask", &[AtOr(0, F(0.0)), Given]);

        // The signal by name, which is node's default form and the only one a
        // declared parameter can say: node also takes a number, and a
        // parameter that is `string | number` would need a union the table
        // cannot spell. A number written here is an error naming the type.
        opt1 kill(Num, Str) -> Void =
            Lower::Rt("ts_kill", &[At(0), AtOr(1, S("SIGTERM"))]);

        opt1 emitWarning(Str, Str) -> Void =
            Lower::Rt("ts_emit_warning", &[At(0), AtOr(1, Lit::Undef)]);

        fn memoryUsage() -> _ from memory_ty = Lower::Rt("ts_memory_usage", &[Ops]);
        // With a previous reading, the difference from it, which is what makes
        // this measurable across a section of a program.
        opt0 cpuUsage(Opts) -> _ from cpu_ty =
            Lower::Custom(crate::build::lower::process::cpu_usage);
        fn resourceUsage() -> _ from resource_ty =
            Lower::Rt("ts_resource_usage", &[Ops]);

        // Seconds and nanoseconds since an arbitrary point, as a pair. One
        // clock read: taking the two halves from two reads would let a second
        // tick between them.
        opt0 hrtime((Tuple<Num, Num>)) -> (Tuple<Num, Num>) =
            Lower::Custom(crate::build::lower::process::hrtime);

        fn availableMemory() -> Num = Lower::Rt("ts_os_freemem", &[]);
        // Node answers the cgroup limit where there is one and zero otherwise,
        // and reading a cgroup is a filesystem walk whose answer differs
        // between the two cgroup versions. Declared so the surface is one
        // list; a program reaching it is told which member is missing.
        fn constrainedMemory() -> Num = Lower::Todo;

        // Declared and not built, each for a reason that is not effort.
        //
        // `release` names node's own download URLs for the running binary, and
        // a compiled program is not one of those.
        prop release() -> Void = Lower::Todo;
        // The inspector, which this has none of.
        prop debugPort() -> Num = Lower::Todo;
        // How node was configured when it was compiled.
        prop config() -> Void = Lower::Todo;
        // The channel to a parent that spawned this with an IPC pipe, which
        // needs `child_process` first.
        prop connected() -> Bool = Lower::Todo;
        fn disconnect() -> Void = Lower::Todo;
        fn send(Str) -> Bool = Lower::Todo;
        fn loadEnvFile(Str) -> Void = Lower::Todo;
        fn setUncaughtExceptionCaptureCallback(Str) -> Void = Lower::Todo;
        fn hasUncaughtExceptionCaptureCallback() -> Bool = Lower::Todo;
        fn setSourceMapsEnabled(Bool) -> Void = Lower::Todo;
        fn setegid(Num) -> Void = Lower::Todo;
        fn seteuid(Num) -> Void = Lower::Todo;
        fn setgid(Num) -> Void = Lower::Todo;
        fn setuid(Num) -> Void = Lower::Todo;
        fn setgroups([Num]) -> Void = Lower::Todo;
        fn initgroups(Str, Num) -> Void = Lower::Todo;
    }

    // `process.hrtime.bigint()`, which is the same clock read whole rather
    // than split. A namespace on a member that is itself callable, which the
    // table says by naming the surface for the path.
    "process.hrtime" {
        fn bigint() -> BigInt = Lower::Rt("ts_hrtime_bigint", &[]);
    }

    "process.memoryUsage" {
        fn rss() -> Num = Lower::Rt("ts_rss", &[]);
    }
}

fn memory_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    record::ty(r, "MemoryUsage")
}

fn resource_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    record::ty(r, "ResourceUsage")
}

/// `cpuUsage()` and `cpuUsage(previous)`, whose argument is a reading this
/// same member answered. The declared parameter cannot say that, so the rule
/// checks it: anything else would be two numbers read out of the wrong fields.
fn cpu_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    let want = record::ty(r, "CpuUsage")?;
    match r.args().first() {
        None => Ok(want),
        Some(got) if got.inner() == &want => Ok(want),
        Some(got) => Err(format!(
            "`process.cpuUsage` takes a previous reading of its own, which is \
             `{{ user: number, system: number }}`, and this is a `{got}`"
        )),
    }
}
