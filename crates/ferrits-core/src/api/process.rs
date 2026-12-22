//! The `process` global, which is not an import and is also a module.
//!
//! Three members carry a namespace of their own -- `process.hrtime.bigint`
//! and `process.memoryUsage.rss` -- and those are surfaces named for the whole
//! path, exactly as `util.types` is. Nothing about the lookup knows they are
//! nested. `process.report` is the same with no member at the name: an object
//! in node, and here a namespace that reads as one.

use std::sync::Arc;
use super::*;

mod tabled {
    use super::*;

    members! {
        "process" {
        opt0 exit(Num) -> Never = Lower::Rt("ts_exit", &[AtOr(0, Lit::F64(0.0)), Have(0)]);
        opt0 reallyExit(Num) -> Never = Lower::Rt("ts_exit", &[AtOr(0, Lit::F64(0.0)), Have(0)]);
        fn openStdin() -> Stdio = Lower::Rt("ts_stdio", &[Const(F(0.0))]);
        prop noProcessWarnings() -> Bool = Lower::Const(B(false));
        prop sourceMapsEnabled() -> Bool = Lower::Const(B(false));
        prop moduleLoadList() -> [Str] = Lower::Rt("ts_exec_argv", &[]);
        fn cwd() -> Str = Lower::Rt("ts_cwd", &[]);
        fn chdir(Str) -> Void = Lower::Rt("ts_chdir", &[At(0)]);
        // `SIGABRT` rather than a non-zero exit, so that what a core dump names
        // is the process that failed.
        fn abort() -> Never = Lower::Rt("ts_abort", &[]);
        fn uptime() -> Num = Lower::Rt("ts_process_uptime", &[]);
        // A signal by its name, or `exit`, which are the events node's
        // `process` emits that this runtime does. The name may be computed, a
        // signal's listener taking the same one argument whichever it is.
        fn on(Str, _) -> _ hint process_listener from process_on_ty =
            Lower::Custom(crate::build::lower::process::on);
        fn once(Str, _) -> _ hint process_listener from process_on_ty =
            Lower::Custom(crate::build::lower::process::on);
        fn off(Str, _) -> _ hint process_listener from process_on_ty =
            Lower::Custom(crate::build::lower::process::on);
        fn addListener(Str, _) -> _ hint process_listener from process_on_ty =
            Lower::Custom(crate::build::lower::process::on);
        fn removeListener(Str, _) -> _ hint process_listener from process_on_ty =
            Lower::Custom(crate::build::lower::process::on);
        // The module named at the call, as a value: one per module, so which
        // one is the string written there and the word carries nothing.
        fn getBuiltinModule(Str) -> _ from builtin_module_ty =
            Lower::Custom(crate::build::lower::process::builtin_module);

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
        prop platform() -> Str = Lower::Config(crate::compilation::Field::Platform);
        prop arch() -> Str = Lower::Config(crate::compilation::Field::NodeArch);
        prop pid() -> Num = Lower::Rt("ts_pid", &[]);
        prop ppid() -> Num = Lower::Rt("ts_ppid", &[]);
        prop title() -> Str = Lower::Rt("ts_title", &[]);
        set title(Str) -> Void = Lower::Rt("ts_set_title", &[At(0)]);

        // `process.version` is node's, and `process.versions` carries `node`
        // beside `ferrits`. Both are a claim about the API surface rather than
        // about which binary is running, which is how bun and deno answer
        // them, and both are the version `mise.toml` pins so that the claim
        // and the gate cannot drift. A package manager tests a package's
        // `engines` range against `process.version`, and this compiler's own
        // version failed every one.
        //
        // It used to be absent, on the reasoning that a program asking whether
        // it is under node deserves the truth. What that produced was worse:
        // every cross-runtime library fell past its bun, deno and node
        // branches into the browser one, which is the surface this compiler
        // supports least. `tests/conformance/versions.ts` pins both halves.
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
        fn listenerCount(Str) -> Num = Lower::Rt("ts_process_listener_count", &[At(0)]);
        // The signal is a name or a number, which the runtime reads off the
        // `unknown` it arrives as; left off it is `SIGTERM`.
        opt1 kill(Num, Unknown) -> Void =
            Lower::Rt("ts_kill", &[At(0), AtOr(1, Lit::Undef)]);

        opt1 emitWarning(Str, Str) -> Void =
            Lower::Rt("ts_emit_warning", &[At(0), AtOr(1, Lit::Undef)]);

        fn memoryUsage() -> _ from memory_ty = Lower::Rt("ts_memory_usage", &[Ops]);
        // With a previous reading, the difference from it, which is what makes
        // this measurable across a section of a program.
        opt0 cpuUsage(Opts) -> _ from cpu_ty =
            Lower::Custom(crate::build::lower::process::cpu_usage);
        // The same reading for the calling thread alone, which is what a
        // worker measures itself by.
        opt0 threadCpuUsage(Opts) -> _ from cpu_ty =
            Lower::Custom(crate::build::lower::process::cpu_usage);
        fn resourceUsage() -> _ from resource_ty =
            Lower::Rt("ts_resource_usage", &[Ops]);

        // Seconds and nanoseconds since an arbitrary point, as a pair. One
        // clock read: taking the two halves from two reads would let a second
        // tick between them.
        opt0 hrtime((Tuple<Num, Num>)) -> (Tuple<Num, Num>) =
            Lower::Custom(crate::build::lower::process::hrtime);

        // Node's names for what it counts as keeping the loop up, of which
        // this answers `Timeout` and `Immediate`, the two node counts. Its
        // requests and handles, a file operation in flight and a socket and a
        // standard stream among them, are in front of those in node's list
        // and absent from this one: `runtime/async.c` says why beside the
        // helper, and `docs/design/contract.md` names the divergence.
        fn getActiveResourcesInfo() -> [Str] = Lower::Rt("ts_active_resources", &[]);

        fn availableMemory() -> Num = Lower::Rt("ts_os_freemem", &[]);
        // What the control group this process is in allows it, which is what
        // a program sizing a cache inside a container reads rather than the
        // machine's own total.
        //
        // This line used to say node answers zero where there is no limit.
        // Node's documentation says that and node does not: it answers
        // `UINT64_MAX`, which is `18446744073709552000` as a double, and one
        // cgroup whose `memory.max` reads `max` settles it.
        fn constrainedMemory() -> Num =
            Lower::Rt("ts_constrained_memory", &[]);

        // Declared and not going to be built, each for a reason that is a
        // decision rather than effort.
        //
        // `release` names node's own download URLs for the running binary and
        // `config` says how that binary was configured when it was compiled.
        // A program built here is neither of those things, and answering
        // node's would be a claim about a binary nobody has.
        // The declared type is `Str` rather than `Void` for both: nothing can
        // observe it, a refusal being what the read answers, and `void` made
        // `console.log(process.release)` complain about printing one instead
        // of saying why the member is not there.
        prop release() -> Str =
            Lower::Refused("these name node's own downloads for the binary that is \
                            running, and a compiled program is not one of them");
        prop config() -> Str =
            Lower::Refused("this says how the node binary was configured when it \
                            was compiled, and there is no such binary here");
        // Node's default inspector debug port (9229).
        prop debugPort() -> Num = Lower::Const(I(9229));
        // Every frame the program had was compiled away, so there is nothing
        // for a source map to name.
        fn setSourceMapsEnabled(Bool) -> Void =
            Lower::Refused("a compiled program has no JavaScript frames for a \
                            source map to name");
        // A compiled binary has no Node CLI flags or `NODE_OPTIONS` parser.
        prop allowedNodeEnvironmentFlags() -> Str =
            Lower::Refused("a compiled program has no Node CLI flags or `NODE_OPTIONS`");
        // Node's internal C++ bindings do not exist in a compiled program.
        fn binding(Str) -> Str =
            Lower::Refused("`process.binding` exposes Node's internal C++ bindings, \
                            which do not exist in a compiled program");
        prop domain() -> Str =
            Lower::Refused("the deprecated `domain` module is not built here");
        prop finalization() -> Str =
            Lower::Refused("`FinalizationRegistry` and `process.finalization` are \
                            refused rather than approximated under reference counting");
        fn dlopen(_, _) -> Void = Lower::Todo;
        opt1 execve(Str, [Str], (Record<Str>)) -> Never =
            Lower::Rt("ts_execve", &[At(0), AtOr(1, Lit::Undef), AtOr(2, Lit::Undef)]);
        fn addUncaughtExceptionCaptureCallback((Fn(Error) -> Void)) -> Void =
            Lower::Rt("ts_add_uncaught_capture", &[At(0)]);
        fn ref(_) -> Void = Lower::Custom(crate::build::lower::process::ref_handle);
        fn unref(_) -> Void = Lower::Custom(crate::build::lower::process::ref_handle);

        // Declared and not built. The channel to whoever spawned this with an
        // IPC pipe, which is not `child_process` and never was: node finds it
        // through `NODE_CHANNEL_FD` in the environment, so what a compiled
        // program needs is that descriptor and node's own framing over it,
        // newline-delimited JSON with a handle-passing case beside it.
        //
        // All three are `undefined` in node where there is no channel rather
        // than a function that answers false, which is why `connected` says
        // `_` here: `boolean | undefined` is what it would have to be.
        prop connected() -> (Opt<Bool>) = Lower::Const(U);
        prop isBun() -> (Opt<Bool>) = Lower::Const(U);
        fn disconnect() -> Void = Lower::Todo;
        fn send(Str) -> Bool = Lower::Todo;
        // Node's own `.env` parser, which is neither dotenv's nor a line
        // split: quotes span lines, `export` is allowed in front and `#`
        // starts a comment. `util.parseEnv` is the same parser and the two
        // will be one when either is built.
        // `util.parseEnv` over a file, with each name put into `process.env`
        // that is not already there: a name the environment carries wins,
        // which is what makes a `.env` a default rather than an override and
        // is node's own answer. The path defaults to `.env` in the working
        // directory, and a missing file is the syscall's error.
        opt0 loadEnvFile(Str) -> Void =
            Lower::Rt("ts_load_env_file", &[AtOr(0, S(".env"))]);
        fn setUncaughtExceptionCaptureCallback((Null<(Fn(Error) -> Void)>)) -> Void =
            Lower::Rt("ts_set_uncaught_capture", &[At(0)]);
        fn hasUncaughtExceptionCaptureCallback() -> Bool =
            Lower::Rt("ts_has_uncaught_capture", &[]);
        // The credentials. Each takes a number or a name, which is `_`
        // because the table has no spelling for `number | string`; the
        // lowering refuses anything else, by name and before the program
        // runs, where node throws at the call.
        fn setuid(_) -> Void = Lower::Custom(crate::build::lower::process::set_id);
        fn seteuid(_) -> Void = Lower::Custom(crate::build::lower::process::set_id);
        fn setgid(_) -> Void = Lower::Custom(crate::build::lower::process::set_id);
        fn setegid(_) -> Void = Lower::Custom(crate::build::lower::process::set_id);
        fn setgroups([Num]) -> Void = Lower::Rt("ts_proc_setgroups", &[At(0)]);
        fn initgroups(_, _) -> Void =
            Lower::Custom(crate::build::lower::process::init_groups);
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

    // The diagnostic report. `getReport` answers the part of node's that is
    // true of a compiled program, which `record.rs` lists beside
    // `ReportHeader`; an error handed to it goes into a section this does not
    // build, so it is taken and not read.
    //
    // The rest is where node writes the same report to a file and what
    // decides when: declared, and not built while the report is a part of
    // node's rather than the whole of it.
    "process.report" {
        opt0 getReport(Error) -> _ from report_ty =
            Lower::Rt("ts_process_report", &[Ops, OpsOf("ReportHeader")]);
        opt0 writeReport(Str, Error) -> Str =
            Lower::Rt("ts_process_write_report", &[AtOr(0, U), AtOr(1, U)]);
        prop compact() -> Bool = Lower::Rt("ts_report_compact", &[]);
        set compact(Bool) -> Void = Lower::Rt("ts_report_set_compact", &[At(0)]);
        prop directory() -> Str = Lower::Rt("ts_report_directory", &[]);
        set directory(Str) -> Void = Lower::Rt("ts_report_set_directory", &[At(0)]);
        prop filename() -> Str = Lower::Rt("ts_report_filename", &[]);
        set filename(Str) -> Void = Lower::Rt("ts_report_set_filename", &[At(0)]);
        prop signal() -> Str = Lower::Rt("ts_report_signal", &[]);
        set signal(Str) -> Void = Lower::Rt("ts_report_set_signal", &[At(0)]);
        prop reportOnFatalError() -> Bool = Lower::Rt("ts_report_on_fatal", &[]);
        set reportOnFatalError(Bool) -> Void = Lower::Rt("ts_report_set_on_fatal", &[At(0)]);
        prop reportOnSignal() -> Bool = Lower::Rt("ts_report_on_signal", &[]);
        set reportOnSignal(Bool) -> Void = Lower::Rt("ts_report_set_on_signal", &[At(0)]);
        prop reportOnUncaughtException() -> Bool = Lower::Rt("ts_report_on_uncaught", &[]);
        set reportOnUncaughtException(Bool) -> Void = Lower::Rt("ts_report_set_on_uncaught", &[At(0)]);
        prop excludeNetwork() -> Bool = Lower::Rt("ts_report_exclude_network", &[]);
        set excludeNetwork(Bool) -> Void = Lower::Rt("ts_report_set_exclude_network", &[At(0)]);
        prop excludeEnv() -> Bool = Lower::Rt("ts_report_exclude_env", &[]);
        set excludeEnv(Bool) -> Void = Lower::Rt("ts_report_set_exclude_env", &[At(0)]);
    }

    "process.features" {
        prop inspector() -> Bool = Lower::Const(B(false));
        prop debug() -> Bool = Lower::Const(B(false));
        prop uv() -> Bool = Lower::Const(B(false));
        prop ipv6() -> Bool = Lower::Const(B(true));
        prop tls_alpn() -> Bool = Lower::Const(B(true));
        prop tls_sni() -> Bool = Lower::Const(B(true));
        prop tls_ocsp() -> Bool = Lower::Const(B(false));
        prop tls() -> Bool = Lower::Const(B(true));
        prop openssl_is_boringssl() -> Bool = Lower::Const(B(true));
        prop cached_builtins() -> Bool = Lower::Const(B(false));
        prop require_module() -> Bool = Lower::Const(B(true));
        prop dtls() -> Bool = Lower::Const(B(false));
        prop quic() -> Bool = Lower::Const(B(true));
        prop typescript() -> Bool = Lower::Const(B(true));
    }
}
}

const TO_STRING_TAG_MEMBER: Member = Member {
    surface: "process",
    name: "@@toStringTag",
    params: |_: &Ty| vec![],
    ret: |_: &Ty| Ty::Str,
    return_inferred: false,
    min: 0,
    is_variadic: false,
    is_rest: false,
    is_property: true,
    is_setter: false,
    ret_from: None,
    params_from: None,
    tuple_args: &[],
    bag: None,
    lower: Lower::Const(S("process")),
    value: None,
};

const fn copy_member(m: &Member) -> Member {
    Member {
        surface: m.surface,
        name: m.name,
        params: m.params,
        ret: m.ret,
        return_inferred: m.return_inferred,
        min: m.min,
        is_variadic: m.is_variadic,
        is_rest: m.is_rest,
        is_property: m.is_property,
        is_setter: m.is_setter,
        ret_from: m.ret_from,
        params_from: m.params_from,
        tuple_args: m.tuple_args,
        bag: m.bag,
        lower: m.lower,
        value: m.value,
    }
}

const ALL_LEN: usize = tabled::MEMBERS.len() + 1;
static ALL: [Member; ALL_LEN] = {
    let mut out = [const { copy_member(&TO_STRING_TAG_MEMBER) }; ALL_LEN];
    let mut i = 0;
    while i < tabled::MEMBERS.len() {
        out[i] = copy_member(&tabled::MEMBERS[i]);
        i += 1;
    }
    out[tabled::MEMBERS.len()] = copy_member(&TO_STRING_TAG_MEMBER);
    out
};

pub static MEMBERS: &[Member] = &ALL;
pub static SURFACES: &[&str] = tabled::SURFACES;

/// A listener takes the signal's name, or for `exit` the status.
fn process_listener(before: &[Ty], _: &[Ty], _: Option<&Ty>) -> Vec<Ty> {
    let exit = matches!(before.first(), Some(Ty::StrLit(n)) if n == "exit");
    let takes = if exit { Ty::Num } else { Ty::Str };
    vec![Ty::Void, Ty::Fn(Arc::new(crate::ty::FnTy::new(vec![takes], Ty::Never)))]
}

/// The listener `process.on` was handed, against the event it named, and
/// `process` itself, which registrations chain off.
fn process_on_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    let exit = r.written_name(0).as_deref() == Some("exit");
    let Some(Ty::Fn(f)) = r.args().get(1).map(|t| t.inner().clone()) else {
        return Err("a `process` event needs a listener".into());
    };
    let takes = if exit { Ty::Num } else { Ty::Str };
    if f.params.len() > 1 || f.params.first().is_some_and(|p| !r.compatible(&takes, p)) {
        let what = if exit { "the status the process exits with" } else { "the signal's name" };
        return Err(format!("this listener is handed {what}, a `{takes}`, and nothing else"));
    }
    Ok(Ty::Module(crate::loader::Dep::Builtin("process")))
}

/// What `getBuiltinModule` answers: the module its specifier names, or
/// `undefined` for one node does not have.
fn builtin_module_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    // A specifier the program computed names one of node's modules, which
    // one decided as it runs, or none.
    let Some(spec) = r.written_name(0) else {
        return Ok(Ty::Module(crate::loader::Dep::AnyBuiltin).opt());
    };
    Ok(match crate::api::normalise_specifier(&spec) {
        Some(m) => Ty::Module(crate::loader::Dep::Builtin(m)),
        None => Ty::Undef,
    })
}

fn memory_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    record::ty(r, "MemoryUsage")
}

fn resource_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    record::ty(r, "ResourceUsage")
}

fn report_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    record::ty(r, "Report")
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
            "`process.{}` takes a previous reading of its own, which is \
             `{{ user: number, system: number }}`, and this is a `{got}`",
            r.member()
        )),
    }
}
