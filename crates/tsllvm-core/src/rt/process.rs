//! `process`.

use super::{Flag, Rt, f, rt, Own};

pub(super) static MEMBERS: &[Rt] = &[
    rt("ts_argv", "ptr", &[], Flag::NOUNWIND).own(Own::UNTOUCHED),
    rt("ts_argv0", "ptr", &[], Flag::NOUNWIND),
    rt("ts_exec_argv", "ptr", &[], Flag::NOUNWIND),
    rt("ts_exec_path", "ptr", &[], Flag::NOUNWIND),
    rt("ts_env", "ptr", &[], f(Flag::NOUNWIND, Flag::READONLY)),
    rt("ts_exit", "void", &["double", "i32"], f(Flag::NORETURN, Flag::NOUNWIND)),
    // `runtime/procsig.c`: a listener for a signal by name, or `exit`.
    rt("ts_process_on", "void", &["ptr", "ptr", "double"], Flag::NONE),
    rt("ts_process_listener_count", "double", &["ptr"], Flag::NOUNWIND),
    rt("ts_abort", "void", &[], f(Flag::NORETURN, Flag::NOUNWIND)),
    rt("ts_cwd", "ptr", &[], Flag::NOUNWIND),
    // The one here that reports what the kernel refused, as a thrown `Error`.
    rt("ts_chdir", "void", &["ptr"], Flag::NONE),
    rt("ts_platform", "ptr", &[], Flag::NOUNWIND),
    rt("ts_pid", "double", &[], Flag::NOUNWIND),
    rt("ts_ppid", "double", &[], Flag::NOUNWIND),
    rt("ts_title", "ptr", &[], Flag::NOUNWIND),
    rt("ts_set_title", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_version", "ptr", &[], Flag::NOUNWIND),
    rt("ts_versions", "ptr", &[], Flag::NOUNWIND),
    rt("ts_exit_code", "double", &[], Flag::NOUNWIND),
    rt("ts_set_exit_code", "void", &["double"], Flag::NOUNWIND),
    // What `main` returns in a program that set one. `emit.rs` calls it
    // directly rather than through the table's lowering, which is why it is
    // here without a member naming it.
    rt("ts_exit_status", "i32", &[], Flag::NOUNWIND),
    rt("ts_process_uptime", "double", &[], Flag::NOUNWIND),
    // The credentials. Each is one syscall and each throws what node throws:
    // the code from libuv's table and the text from `strerror`, which is not
    // the pair an `fs` failure prints. A name rather than a number is looked
    // up first, and one that is not there is its own message.
    rt("ts_proc_setid", "void", &["i64", "double", "ptr"], Flag::NONE),
    rt("ts_proc_setgroups", "void", &["ptr"], Flag::NONE),
    rt("ts_proc_initgroups", "void", &["double", "ptr", "double", "ptr"], Flag::NONE),
    // `node:perf_hooks`, which is the same two clocks in the units the Web
    // timing standard gives them.
    // The control group's memory limit, which is two files read and no
    // allocation at all.
    rt("ts_constrained_memory", "double", &[], Flag::NOUNWIND),
    rt("ts_perf_now", "double", &[], f(Flag::NOUNWIND, Flag::READONLY)),
    rt("ts_perf_time_origin", "double", &[], Flag::NOUNWIND),
    // The two optional readings this is a span between, as null pointers where
    // the call left them out.
    rt("ts_perf_elu", "ptr", &["ptr", "ptr"], Flag::NOUNWIND),
    // The user timing half: the entries a program marks and measures, and the
    // buffer they go into. `measure` names a mark that was never set the way
    // node does, which is a `SyntaxError` and so the one of these that throws.
    rt("ts_perf_entry_dup", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_perf_entry_drop", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_perf_entry_name", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_perf_entry_type", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_perf_entry_start", "double", &["ptr"], Flag::NOUNWIND),
    rt("ts_perf_entry_duration", "double", &["ptr"], Flag::NOUNWIND),
    rt("ts_perf_mark", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_perf_measure", "ptr", &["ptr", "ptr", "ptr"], Flag::NONE),
    rt("ts_perf_entries", "ptr", &[], Flag::NOUNWIND),
    rt("ts_perf_entries_by_name", "ptr", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_perf_entries_by_type", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_perf_clear_marks", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_perf_clear_measures", "void", &["ptr"], Flag::NOUNWIND),
    // `node:tty`'s one member that is not a stream.
    rt("ts_isatty", "i32", &["double"], Flag::NOUNWIND),
    rt("ts_hrtime_ns", "i64", &[], Flag::NOUNWIND),
    rt("ts_hrtime_bigint", "ptr", &[], Flag::NOUNWIND),
    rt("ts_getuid", "double", &[], Flag::NOUNWIND),
    rt("ts_geteuid", "double", &[], Flag::NOUNWIND),
    rt("ts_getgid", "double", &[], Flag::NOUNWIND),
    rt("ts_getegid", "double", &[], Flag::NOUNWIND),
    rt("ts_getgroups", "ptr", &[], Flag::NOUNWIND),
    rt("ts_umask", "double", &["double", "i64"], Flag::NOUNWIND),
    // A signal name this platform has not got is a `TypeError`, and a kernel
    // refusal is an `Error`.
    rt("ts_kill", "void", &["double", "ptr"], Flag::UNKNOWN),
    rt("ts_emit_warning", "void", &["ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)).own(Own::UNTOUCHED),
    rt("ts_rss", "double", &[], Flag::NOUNWIND),
    rt("ts_memory_usage", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_cpu_usage", "ptr", &["double", "double", "ptr"], Flag::NOUNWIND),
    rt("ts_thread_cpu_usage", "ptr", &["double", "double", "ptr"], Flag::NOUNWIND),
    rt("ts_resource_usage", "ptr", &["ptr"], Flag::NOUNWIND),
    // `runtime/os.c`, being mostly what the machine is: the report and the
    // header inside it, each with its own counting operations.
    rt("ts_process_report", "ptr", &["ptr", "ptr"], Flag::NOUNWIND),
    // `runtime/async.c`, which owns the timers and the check queue it counts.
    rt("ts_active_resources", "ptr", &[], f(Flag::NOUNWIND, Flag::LOOP)),
];
