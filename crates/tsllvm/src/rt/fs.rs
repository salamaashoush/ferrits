//! `node:fs`, `node:fs/promises`, `Stats` and `FileHandle`.

use super::{Flag, Rt, f, rt};

pub(super) static MEMBERS: &[Rt] = &[
    // The sync half. Every one of these throws an `Error` whose message is
    // node's, so none is `NOUNWIND` except the one that answers a question
    // rather than doing anything: `existsSync` has no failure to report.
    rt("ts_read_file", "ptr", &["ptr"], Flag::NONE),
    // `process.loadEnvFile`, which is that read and `util.parseEnv` over it.
    // It throws what the read throws, so it is not `NOUNWIND` either.
    rt("ts_load_env_file", "void", &["ptr"], Flag::NONE),
    // The same read answering a `Buffer`, and the same read spelled in an
    // encoding that is not UTF-8. Node answers the first where no encoding was
    // asked for, which is the form a program reading anything but text uses.
    rt("ts_read_file_bytes", "ptr", &["ptr"], Flag::NONE),
    rt("ts_read_file_enc", "ptr", &["ptr", "ptr"], Flag::NONE),
    rt("ts_write_file", "void", &["ptr", "ptr", "i32"], Flag::NONE),
    rt("ts_write_file_bytes", "void", &["ptr", "ptr", "i32"], Flag::NONE),
    rt("ts_write_file_enc", "void", &["ptr", "ptr", "ptr", "i32"], Flag::NONE),
    // The same two writes opened the way their options say: node's own flag
    // spelling, or the null pointer for the member's default, and the mode.
    rt("ts_write_file_as", "void", &["ptr", "ptr", "ptr", "double", "i32"], Flag::NONE),
    rt("ts_write_file_bytes_as", "void", &["ptr", "ptr", "ptr", "double", "i32"], Flag::NONE),
    rt("ts_exists", "i32", &["ptr"], Flag::NOUNWIND),
    rt("ts_readdir", "ptr", &["ptr", "i32"], Flag::NONE),
    rt("ts_mkdir", "void", &["ptr", "i32", "double"], Flag::NONE),
    // The same, answering the first directory `recursive` had to make.
    rt("ts_mkdir_made", "ptr", &["ptr", "i32", "double"], Flag::NONE),
    rt("ts_unlink", "void", &["ptr"], Flag::NONE),
    rt("ts_rmdir", "void", &["ptr"], Flag::NONE),
    rt("ts_rm", "void", &["ptr", "i32", "i32"], Flag::NONE),
    rt("ts_access", "void", &["ptr", "double"], Flag::NONE),
    rt("ts_rename", "void", &["ptr", "ptr"], Flag::NONE),
    rt("ts_copy_file", "void", &["ptr", "ptr", "double"], Flag::NONE),
    rt("ts_cp", "void", &["ptr", "ptr", "i32", "i32", "i32"], Flag::NONE),
    rt("ts_stat", "ptr", &["ptr", "i32", "i32"], Flag::NONE),
    rt("ts_chmod", "void", &["ptr", "double"], Flag::NONE),
    rt("ts_chown", "void", &["ptr", "double", "double", "i32"], Flag::NONE),
    rt("ts_link", "void", &["ptr", "ptr", "i32"], Flag::NONE),
    rt("ts_readlink", "ptr", &["ptr"], Flag::NONE),
    rt("ts_realpath", "ptr", &["ptr"], Flag::NONE),
    rt("ts_truncate", "void", &["ptr", "double"], Flag::NONE),
    rt("ts_utimes", "void", &["ptr", "double", "double", "i32"], Flag::NONE),
    rt("ts_mkdtemp", "ptr", &["ptr"], Flag::NONE),
    rt("ts_statfs", "ptr", &["ptr", "ptr"], Flag::NONE),
    // `opendir` and the handle it answers. Opening throws what every other
    // `fs` call throws, and reading a handle that was closed throws node's own
    // words for that rather than the `EBADF` the syscall would have given.
    rt("ts_opendir", "ptr", &["ptr"], Flag::NONE),
    rt("ts_dir_path", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_dir_read_sync", "ptr", &["ptr"], Flag::NONE),
    rt("ts_dir_close_sync", "void", &["ptr"], Flag::NONE),
    // The same read twice: `dir.read()` settles with the entry or with `null`,
    // and the loop's step ends the promise at the end of the directory
    // instead. `ts_dir_step_done` is what tells the two apart, which is the
    // pair a stream and an async generator answer too.
    rt("ts_opendir_async", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_dir_read", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_dir_step", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_dir_step_done", "i32", &["ptr"], Flag::NOUNWIND),
    rt("ts_dir_close", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_dir_dup", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_dir_drop", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    // `util`'s three, which are the same libuv table this file throws from,
    // answered rather than raised. The first throws on a value that is not a
    // negative integer, which is what node does.
    rt("ts_uv_error_text", "ptr", &["double", "i32"], Flag::NONE),
    rt("ts_uv_error_map", "ptr", &[], Flag::NOUNWIND),
    // `runtime/glob.c`. Each of the three takes the pattern or the array of
    // them, `cwd`, the `exclude` patterns, the `exclude` function, and a word
    // saying which of those shapes were written. Two of them can throw: a
    // pattern minimatch turns into a regular expression the engine refuses is
    // a `SyntaxError`, a `cwd` may be a URL that is not a file's, and
    // `exclude` is the program's own code. The generator builds nothing until
    // it is stepped, so making one cannot. It and the promise read the tree
    // on the pool, so they need the loop.
    rt("ts_glob", "ptr", &["ptr", "ptr", "ptr", "ptr", "i64"], Flag::NONE),
    rt("ts_glob_iter", "ptr", &["ptr", "ptr", "ptr", "ptr", "i64"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_glob_all", "ptr", &["ptr", "ptr", "ptr", "ptr", "i64"], Flag::LOOP),
    rt("ts_path_matches_glob", "i32", &["ptr", "ptr"], Flag::NONE),
    rt("ts_readv_sync", "double", &["double", "ptr", "double"], Flag::NONE),
    rt("ts_writev_sync", "double", &["double", "ptr", "double"], Flag::NONE),
    // The descriptor half, which answers and takes a number.
    rt("ts_open_sync", "double", &["ptr", "ptr", "double"], Flag::NONE),
    rt("ts_close_sync", "void", &["double"], Flag::NONE),
    rt("ts_fstat_sync", "ptr", &["double"], Flag::NONE),
    rt("ts_ftruncate_sync", "void", &["double", "double"], Flag::NONE),
    rt("ts_fchmod_sync", "void", &["double", "double"], Flag::NONE),
    rt("ts_fchown_sync", "void", &["double", "double", "double"], Flag::NONE),
    rt("ts_fsync_sync", "void", &["double", "i32"], Flag::NONE),
    rt("ts_futimes_sync", "void", &["double", "double", "double"], Flag::NONE),
    rt("ts_read_sync", "double", &["double", "ptr", "double", "double", "double", "i32"], Flag::NONE),
    rt("ts_write_sync", "double", &["double", "ptr", "double", "double", "double", "i32"], Flag::NONE),
    // `node:fs/promises`. Each hands its syscall to the threadpool and answers
    // a pending promise, and each rejects rather than throwing, so nothing
    // unwinds out of one. The message a rejection carries is node's, which is
    // libuv's error table rather than `strerror`'s.
    rt("ts_read_file_async", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_read_file_bytes_async", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_read_file_enc_async", "ptr", &["ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_write_file_async", "ptr", &["ptr", "ptr", "i32"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_write_file_bytes_async", "ptr", &["ptr", "ptr", "i32"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_write_file_async_as", "ptr", &["ptr", "ptr", "ptr", "double", "i32"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_write_file_bytes_async_as", "ptr", &["ptr", "ptr", "ptr", "double", "i32"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_unlink_async", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_rmdir_async", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_mkdir_async", "ptr", &["ptr", "i32", "double"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_mkdir_made_async", "ptr", &["ptr", "i32", "double", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_access_async", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_rename_async", "ptr", &["ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_copy_file_async", "ptr", &["ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_readdir_async", "ptr", &["ptr", "i32", "i32"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_rm_async", "ptr", &["ptr", "i64", "i32", "i32"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_cp_async", "ptr", &["ptr", "ptr", "i64", "i32", "i32", "i32"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_stat_async", "ptr", &["ptr", "i32"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_statfs_async", "ptr", &["ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_open_async", "ptr", &["ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_chmod_async", "ptr", &["ptr", "double"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_chown_async", "ptr", &["ptr", "double", "double", "i32"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_link_async", "ptr", &["ptr", "ptr", "i32"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_readlink_async", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_realpath_async", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_truncate_async", "ptr", &["ptr", "double"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_utimes_async", "ptr", &["ptr", "double", "double", "i32"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_mkdtemp_async", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    // What `stat` answers: fourteen numbers behind one accessor, and the mode
    // tests behind another. The index and the `S_IFMT` value are constants the
    // table passes, which is why neither needs a helper per field.
    rt("ts_stats_field", "double", &["ptr", "i64"], f(Flag::NOUNWIND, Flag::LOOP)),
    // The four times again, as whole nanoseconds. A `double` is short of about
    // 400 of them for any date since 1970, which is the difference between
    // `atimeMs` and what `atimeInstant` has to print.
    rt("ts_stats_ns", "ptr", &["ptr", "i64"], f(Flag::NOUNWIND, Flag::LOOP)),
    // The same store read as `BigIntStats` reads it: one of the ten integers
    // with every bit the kernel answered, and a `*Ms` field as the nanoseconds
    // over a million.
    rt("ts_stats_big", "ptr", &["ptr", "i64"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_stats_big_ms", "ptr", &["ptr", "i64"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_stats_mode_is", "i32", &["ptr", "i64"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_stats_dup", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_stats_drop", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),

    // `watchFile`'s watcher: the path, the interval, whether it keeps the loop
    // up, and the listener the call was given.
    rt("ts_watch_file", "ptr", &["ptr", "double", "i32", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_unwatch_file", "void", &["ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_statwatcher_stop", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_statwatcher_ref", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_statwatcher_unref", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_statwatcher_on_change", "void", &["ptr", "ptr", "double", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_statwatcher_dup", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_statwatcher_drop", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    // `fs.watch`, which throws node's error for a path it cannot watch.
    rt("ts_fs_watch", "ptr", &["ptr", "i32", "ptr"], Flag::LOOP),
    rt("ts_fswatcher_close", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_fswatcher_ref", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_fswatcher_unref", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_fswatcher_on_change", "void", &["ptr", "ptr", "double", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_fswatcher_on_error", "void", &["ptr", "ptr", "double", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_fswatcher_on_close", "void", &["ptr", "ptr", "double", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_fswatcher_dup", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_fswatcher_drop", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    // `Dirent`, which `readdir` answers under `withFileTypes`. The kind comes
    // back with the entry, so the questions read bits rather than a `stat`.
    rt("ts_dirent_name", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_dirent_parent", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_dirent_mode_is", "i32", &["ptr", "i64"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_dirent_dup", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_dirent_drop", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_readdir_types", "ptr", &["ptr", "i32"], Flag::NONE),
    // What `open` answers. The drop closes the descriptor if `close` did not.
    rt("ts_fh_fd", "double", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_fh_dup", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_fh_drop", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_fh_close", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_fh_read_file", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_fh_read_file_bytes", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_fh_read_file_enc", "ptr", &["ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_fh_write_file", "ptr", &["ptr", "ptr", "i32"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_fh_write_file_bytes", "ptr", &["ptr", "ptr", "i32"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_fh_stat", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_fh_truncate", "ptr", &["ptr", "double"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_fh_chmod", "ptr", &["ptr", "double"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_fh_chown", "ptr", &["ptr", "double", "double"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_fh_utimes", "ptr", &["ptr", "double", "double"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_fh_sync", "ptr", &["ptr", "i32"], f(Flag::NOUNWIND, Flag::LOOP)),
    // The positioned four. Each answers a record, so each is handed the
    // counting operations the compiler emitted for it, and each checks the
    // range before the work starts, which is a `RangeError` and so unwinds.
    rt(
        "ts_fh_read",
        "ptr",
        &["ptr", "ptr", "double", "double", "double", "ptr"],
        Flag::LOOP,
    ),
    rt(
        "ts_fh_write",
        "ptr",
        &["ptr", "ptr", "double", "double", "double", "ptr"],
        Flag::LOOP,
    ),
    rt("ts_fh_write_text", "ptr", &["ptr", "ptr", "double", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_fh_readv", "ptr", &["ptr", "ptr", "double", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_fh_writev", "ptr", &["ptr", "ptr", "double", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
];
