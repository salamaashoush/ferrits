//! `node:fs`, the synchronous half.
//!
//! Every one of these is the same syscall the promise half runs on a pool
//! thread, run on the thread that asked, and it reports the same way: a
//! failure is a thrown `Error` whose text is node's, which is libuv's error
//! table rather than `strerror`'s. That used not to be true -- the four
//! functions this file had were written against `strerror` with messages of
//! their own -- so the same missing file read differently depending on which
//! half of `fs` a program used.
//!
//! The descriptor members answer a number rather than a `FileHandle`: node's
//! sync surface is written against raw descriptors and its promise surface
//! against handles, and mixing them is using two APIs rather than one.

use std::sync::Arc;
use super::*;

members! {
    "fs" {
        // The read and write pair, whose shape is node's: a `Buffer` where no
        // encoding was asked for and a string where one was, and a string or
        // any typed array to write. One declared parameter cannot say either,
        // so the rule beside each is what checks what it was handed and the
        // lowering is what picks the helper. A write's `mode` and `flag` are
        // how its file is opened, and are values like any other.
        opt1 readFileSync(Str, _) -> _ from read_file_ty =
            Lower::Args(crate::build::lower::fs::read_file);
        opt2 writeFileSync(Str, _, _) -> _ from write_file_ty =
            Lower::Args(crate::build::lower::fs::write_file);
        opt2 appendFileSync(Str, _, _) -> _ from write_file_ty =
            Lower::Args(crate::build::lower::fs::append_file);
        fn existsSync(Str) -> Bool = Lower::Rt("ts_exists", &[At(0)]);
        // `recursive` decides which of two walks this is, and may be whatever
        // the run says. `withFileTypes` decides what the walk answers, which
        // is a result type, so it is known while compiling: written out, or a
        // literal type in the options'. Held as a value this lists names, a
        // function having one result, and `bag` names the options that leaves.
        opt1 readdirSync(Str, Opts) -> _ from readdir_ty bag ReaddirOptions =
            Lower::Args(crate::build::lower::fs::readdir);

        // `recursive` decides which of two behaviours this is: node without
        // it reports EEXIST, and this used to pass `true` always and so never
        // did. Under it node answers the first directory it had to make, which
        // is why the result is a rule.
        opt1 mkdirSync(Str, Opts) -> _ from mkdir_ty bag MkdirOptions =
            Lower::Args(crate::build::lower::fs::mkdir);
        fn unlinkSync(Str) -> Void = Lower::Rt("ts_unlink", &[At(0)]);
        fn rmdirSync(Str) -> Void = Lower::Rt("ts_rmdir", &[At(0)]);
        // `recursive` and `force`: without the first a directory is node's
        // own `EISDIR` error, and without the second a missing path is
        // `ENOENT` rather than nothing at all.
        opt1 rmSync(Str, Opts) -> Void bag RmOptions =
            Lower::Args(crate::build::lower::fs::rm);

        // `{ throwIfNoEntry: false }` answers `undefined` for a path that is
        // not there rather than throwing, and `{ bigint: true }` answers a
        // `BigIntStats`. Each changes the result type: the second has to be
        // known while compiling, and the first, where the run decides it, is
        // the union of the two answers.
        opt1 statSync(Str, Opts) -> _ from stat_ty =
            Lower::Args(crate::build::lower::fs::stat);
        opt1 lstatSync(Str, Opts) -> _ from lstat_ty =
            Lower::Args(crate::build::lower::fs::lstat);
        // The mode defaults to `F_OK`, which asks only whether the path is
        // there.
        opt1 accessSync(Str, Num) -> Void =
            Lower::Rt("ts_access", &[At(0), AtOr(1, F(0.0))]);
        fn renameSync(Str, Str) -> Void = Lower::Rt("ts_rename", &[At(0), At(1)]);
        // `mode` is the `COPYFILE_*` set: refuse an existing destination, or ask
        // for a reflink so that no bytes move at all.
        opt2 copyFileSync(Str, Str, Num) -> Void =
            Lower::Rt("ts_copy_file", &[At(0), At(1), AtOr(2, F(0.0))]);
        // `recursive` is what makes this more than `copyFileSync`: without it a
        // directory is node's own error, and with it the tree is walked. An
        // option this does not read is refused by name rather than accepted
        // and dropped.
        opt2 cpSync(Str, Str, Opts) -> Void bag CpOptions =
            Lower::Args(crate::build::lower::fs::cp);
        fn chmodSync(Str, Num) -> Void = Lower::Rt("ts_chmod", &[At(0), At(1)]);
        fn chownSync(Str, Num, Num) -> Void =
            Lower::Rt("ts_chown", &[At(0), At(1), At(2), Const(B(false))]);
        fn lchownSync(Str, Num, Num) -> Void =
            Lower::Rt("ts_chown", &[At(0), At(1), At(2), Const(B(true))]);
        fn linkSync(Str, Str) -> Void =
            Lower::Rt("ts_link", &[At(0), At(1), Const(B(false))]);
        // The third argument is the link's kind, which only Windows reads.
        opt2 symlinkSync(Str, Str, (Opt<Str>)) -> Void =
            Lower::Rt("ts_link", &[At(0), At(1), Const(B(true))]);
        fn readlinkSync(Str) -> Str = Lower::Rt("ts_readlink", &[At(0)]);
        fn realpathSync(Str) -> Str = Lower::Rt("ts_realpath", &[At(0)]);
        opt1 truncateSync(Str, Num) -> Void =
            Lower::Rt("ts_truncate", &[At(0), AtOr(1, F(0.0))]);
        // Seconds since the epoch, or a `Date`, which node reads as its
        // milliseconds over a thousand.
        fn utimesSync(Str, _, _) -> Void from utimes_ty =
            Lower::Args(crate::build::lower::fs::utimes_sync);
        fn lutimesSync(Str, _, _) -> Void from utimes_ty =
            Lower::Args(crate::build::lower::fs::lutimes_sync);
        fn mkdtempSync(Str) -> Str = Lower::Rt("ts_mkdtemp", &[At(0)]);

        // Every path under `cwd` a pattern names, in the order node's walk
        // finds them: depth first, and the last sibling before the first. The
        // pattern is a string or an array of them and `exclude` an array or a
        // function, neither of which a parameter can say, so the rule checks
        // the first and the check stage types the second off node's own
        // declarations. `withFileTypes` is a result type and is read at the
        // call, as `readdirSync`'s is.
        opt1 globSync(_, _) -> _ from glob_ty =
            Lower::Custom(crate::build::lower::fs::glob);
        // `glob(pattern[, options], callback)`: the same walk with its reads
        // on the pool and the callback as its reaction. What the callback is
        // handed follows `withFileTypes`, so after an options object it is
        // typed by the check stage and the rule holds the two together.
        opt2 glob(_, _, _) -> _ hint glob_params from glob_callback_ty =
            Lower::Custom(crate::build::lower::fs::glob_callback);

        // What filesystem a path is on. `bigint: true` answers the same eight
        // numbers as `BigInt`, which is a second record rather than a flag on
        // this one, and is refused by name.
        opt1 statfsSync(Str, Opts) -> _ from statfs_ty =
            Lower::Rt("ts_statfs", &[At(0), Ops]);

        // The descriptor half. `openSync` answers a number, which is what
        // node's sync surface is written against.
        opt1 openSync(Str, Str, Num) -> Num =
            Lower::Rt("ts_open_sync", &[At(0), AtOr(1, S("r")), AtOr(2, F(438.0))]);
        fn closeSync(Num) -> Void = Lower::Rt("ts_close_sync", &[At(0)]);
        // `{ bigint: true }` here as well. The declared result is the one a
        // call with no options answers, which is what the member held as a
        // value answers too.
        opt1 fstatSync(Num, Opts) -> Stats from fstat_ty =
            Lower::Args(crate::build::lower::fs::fstat);
        opt1 ftruncateSync(Num, Num) -> Void =
            Lower::Rt("ts_ftruncate_sync", &[At(0), AtOr(1, F(0.0))]);
        // The three node has for a descriptor and had here only for a path.
        fn fchmodSync(Num, Num) -> Void =
            Lower::Rt("ts_fchmod_sync", &[At(0), At(1)]);
        fn fchownSync(Num, Num, Num) -> Void =
            Lower::Rt("ts_fchown_sync", &[At(0), At(1), At(2)]);
        fn futimesSync(Num, _, _) -> Void from utimes_ty =
            Lower::Args(crate::build::lower::fs::futimes_sync);
        fn fsyncSync(Num) -> Void =
            Lower::Rt("ts_fsync_sync", &[At(0), Const(B(false))]);
        fn fdatasyncSync(Num) -> Void =
            Lower::Rt("ts_fsync_sync", &[At(0), Const(B(true))]);
        // `position` defaults to -1, which is node's `null`: read from
        // wherever the descriptor is rather than from a fixed offset. A
        // length left off is the rest of the buffer, which no constant can
        // say, so whether one was written travels beside it.
        opt2 readSync(Num, Bytes, Num, Num, (Null<Num>)) -> Num =
            Lower::Rt("ts_read_sync",
                      &[At(0), At(1), AtOr(2, F(0.0)), AtOr(3, F(0.0)), AtOr(4, F(-1.0)), Have(3)]);
        // One descriptor's bytes into or out of several buffers in one
        // syscall, which is what saves the syscall: a header, a body and a
        // terminator are one `writev` rather than three writes.
        opt2 readvSync(Num, [Bytes], Num) -> Num =
            Lower::Rt("ts_readv_sync", &[At(0), At(1), AtOr(2, F(-1.0))]);
        opt2 writevSync(Num, [Bytes], Num) -> Num =
            Lower::Rt("ts_writev_sync", &[At(0), At(1), AtOr(2, F(-1.0))]);
        opt2 writeSync(Num, Bytes, Num, Num, Num) -> Num =
            Lower::Rt("ts_write_sync",
                      &[At(0), At(1), AtOr(2, F(0.0)), AtOr(3, F(0.0)), AtOr(4, F(-1.0)), Have(3)]);

        // A directory read one entry at a time rather than all at once, which
        // is what a program walking a million of them wants. The options node
        // takes are refused by name in the lowering: `recursive` is a walk
        // rather than a flag and `bufferSize` describes an ahead-read this one
        // does not do.
        opt1 opendirSync(Str, Opts) -> Dir =
            Lower::Args(crate::build::lower::fs::opendir);

        // A path watched through the kernel rather than polled, which is why
        // node documents it as the one to prefer over `watchFile` below. The
        // listener is the `change` event's, and the options sit between the
        // two the way `watchFile`'s do: `persistent` and a UTF-8 `encoding`
        // are built, and `recursive` and `signal` are refused by name in the
        // lowering.
        opt1 watch(Str, Opts, (Fn(Str, (Null<Str>)) -> Void)) -> FSWatcher =
            Lower::Custom(crate::build::lower::fs::watch);

        // A stat every `interval`, compared with the one the last poll took.
        // The listener is `(curr, prev)` and both are a `Stats` whatever
        // happened: a path that is not there answers zeroes rather than an
        // error, which is what makes a file appearing an event of its own.
        opt2 watchFile(Str, Opts, (Fn(Stats, Stats) -> Void)) -> StatWatcher =
            Lower::Custom(crate::build::lower::fs::watch_file);
        // The same watcher named from the module rather than from the handle.
        // Given a listener it takes that one off and leaves the watcher
        // running for whatever else is on it; given none it stops the watcher
        // and every listener with it.
        opt1 unwatchFile(Str, (Fn(Stats, Stats) -> Void)) -> Void =
            Lower::Custom(crate::build::lower::fs::unwatch_file);

        // macOS alone has this, and node refuses it everywhere else.
        fn lchmodSync(Str, Num) -> Void =
            Lower::Refused("lchmodSync is only supported on macOS; Linux has no lchmod syscall");
        // The callback forms, which node keeps for compatibility and
        // documents as the ones not to use. Every one of them is
        // `fs/promises`'s call of the same name with a reaction on the end,
        // and one lowering serves all of them: the promise half is lowered by
        // its own line with the callback hidden, so the two cannot come to
        // disagree about what a path or an option means.
        //
        // The callback is `(err, value)`, `null` in the first parameter where
        // nothing went wrong and the value parameter absent where the call
        // answers nothing. `src/build/lower/fs.rs` reads which off these
        // lines, so the declaration is the only place it is written.
        //
        // **The options form of one of these is not declared**, and the
        // reason is no longer the arity. `crate::api::param_at` says how node
        // puts the callback last, so `mkdir(p, opts, cb)` and `mkdir(p, cb)`
        // are one line now; what still stops these is that the options change
        // what the value *is*, as `readdir`'s `withFileTypes` and
        // `readFile`'s encoding do, and the table can say what a member
        // answers as a rule and cannot say what a member's callback takes.
        // `fs/promises` is the built way to ask for either.
        fn readFile(Str, (Fn((Null<Error>), Buffer) -> Void)) -> Void =
            Lower::Custom(crate::build::lower::fs::callback);
        fn writeFile(Str, _, (Fn((Null<Error>)) -> Void)) -> Void =
            Lower::Custom(crate::build::lower::fs::callback);
        fn appendFile(Str, _, (Fn((Null<Error>)) -> Void)) -> Void =
            Lower::Custom(crate::build::lower::fs::callback);
        fn readdir(Str, (Fn((Null<Error>), [Str]) -> Void)) -> Void =
            Lower::Custom(crate::build::lower::fs::callback);
        fn stat(Str, (Fn((Null<Error>), Stats) -> Void)) -> Void =
            Lower::Custom(crate::build::lower::fs::callback);
        fn lstat(Str, (Fn((Null<Error>), Stats) -> Void)) -> Void =
            Lower::Custom(crate::build::lower::fs::callback);

        fn unlink(Str, (Fn((Null<Error>)) -> Void)) -> Void =
            Lower::Custom(crate::build::lower::fs::callback);
        fn rm(Str, (Fn((Null<Error>)) -> Void)) -> Void =
            Lower::Custom(crate::build::lower::fs::callback);
        fn rmdir(Str, (Fn((Null<Error>)) -> Void)) -> Void =
            Lower::Custom(crate::build::lower::fs::callback);
        fn mkdir(Str, (Fn((Null<Error>)) -> Void)) -> Void =
            Lower::Custom(crate::build::lower::fs::callback);
        fn access(Str, (Fn((Null<Error>)) -> Void)) -> Void =
            Lower::Custom(crate::build::lower::fs::callback);
        fn rename(Str, Str, (Fn((Null<Error>)) -> Void)) -> Void =
            Lower::Custom(crate::build::lower::fs::callback);
        fn copyFile(Str, Str, (Fn((Null<Error>)) -> Void)) -> Void =
            Lower::Custom(crate::build::lower::fs::callback);
        fn cp(Str, Str, (Fn((Null<Error>)) -> Void)) -> Void =
            Lower::Custom(crate::build::lower::fs::callback);
        fn link(Str, Str, (Fn((Null<Error>)) -> Void)) -> Void =
            Lower::Custom(crate::build::lower::fs::callback);
        fn symlink(Str, Str, (Fn((Null<Error>)) -> Void)) -> Void =
            Lower::Custom(crate::build::lower::fs::callback);
        fn chmod(Str, Num, (Fn((Null<Error>)) -> Void)) -> Void =
            Lower::Custom(crate::build::lower::fs::callback);
        fn chown(Str, Num, Num, (Fn((Null<Error>)) -> Void)) -> Void =
            Lower::Custom(crate::build::lower::fs::callback);
        fn lchown(Str, Num, Num, (Fn((Null<Error>)) -> Void)) -> Void =
            Lower::Custom(crate::build::lower::fs::callback);
        fn truncate(Str, Num, (Fn((Null<Error>)) -> Void)) -> Void =
            Lower::Custom(crate::build::lower::fs::callback);
        fn utimes(Str, Num, Num, (Fn((Null<Error>)) -> Void)) -> Void =
            Lower::Custom(crate::build::lower::fs::callback);
        fn lutimes(Str, Num, Num, (Fn((Null<Error>)) -> Void)) -> Void =
            Lower::Custom(crate::build::lower::fs::callback);

        fn readlink(Str, (Fn((Null<Error>), Str) -> Void)) -> Void =
            Lower::Custom(crate::build::lower::fs::callback);
        fn realpath(Str, (Fn((Null<Error>), Str) -> Void)) -> Void =
            Lower::Custom(crate::build::lower::fs::callback);
        fn mkdtemp(Str, (Fn((Null<Error>), Str) -> Void)) -> Void =
            Lower::Custom(crate::build::lower::fs::callback);
    }

    // `fs.constants`, which is what `accessSync` and `openSync` take. The
    // numbers are the platform's, so the ones that differ say which platform
    // they are for; `abi-check` has nothing to hold these to, and node reads
    // them out of the same headers.
    "fs.constants" {
        prop F_OK() -> Num = Lower::Const(I(0));
        prop X_OK() -> Num = Lower::Const(I(1));
        prop W_OK() -> Num = Lower::Const(I(2));
        prop R_OK() -> Num = Lower::Const(I(4));

        prop O_RDONLY() -> Num = Lower::Const(I(0));
        prop O_WRONLY() -> Num = Lower::Const(I(1));
        prop O_RDWR() -> Num = Lower::Const(I(2));
        #[cfg(target_os = "linux")]
        prop O_CREAT() -> Num = Lower::Const(I(0o100));
        #[cfg(target_os = "linux")]
        prop O_EXCL() -> Num = Lower::Const(I(0o200));
        #[cfg(target_os = "linux")]
        prop O_NOCTTY() -> Num = Lower::Const(I(0o400));
        #[cfg(target_os = "linux")]
        prop O_TRUNC() -> Num = Lower::Const(I(0o1000));
        #[cfg(target_os = "linux")]
        prop O_APPEND() -> Num = Lower::Const(I(0o2000));
        #[cfg(target_os = "linux")]
        prop O_NONBLOCK() -> Num = Lower::Const(I(0o4000));
        #[cfg(target_os = "linux")]
        prop O_DIRECTORY() -> Num = Lower::Const(I(0o200000));
        #[cfg(target_os = "linux")]
        prop O_NOFOLLOW() -> Num = Lower::Const(I(0o400000));
        #[cfg(target_os = "linux")]
        prop O_SYNC() -> Num = Lower::Const(I(0o4010000));
        #[cfg(target_os = "linux")]
        prop O_DSYNC() -> Num = Lower::Const(I(0o10000));
        #[cfg(target_os = "linux")]
        prop O_DIRECT() -> Num = Lower::Const(I(0o40000));
        #[cfg(target_os = "linux")]
        prop O_NOATIME() -> Num = Lower::Const(I(0o1000000));

        #[cfg(not(target_os = "linux"))]
        prop O_CREAT() -> Num = Lower::Const(I(0x200));
        #[cfg(not(target_os = "linux"))]
        prop O_EXCL() -> Num = Lower::Const(I(0x800));
        #[cfg(not(target_os = "linux"))]
        prop O_NOCTTY() -> Num = Lower::Const(I(0x20000));
        #[cfg(not(target_os = "linux"))]
        prop O_TRUNC() -> Num = Lower::Const(I(0x400));
        #[cfg(not(target_os = "linux"))]
        prop O_APPEND() -> Num = Lower::Const(I(0x8));
        #[cfg(not(target_os = "linux"))]
        prop O_NONBLOCK() -> Num = Lower::Const(I(0x4));
        #[cfg(not(target_os = "linux"))]
        prop O_DIRECTORY() -> Num = Lower::Const(I(0x100000));
        #[cfg(not(target_os = "linux"))]
        prop O_NOFOLLOW() -> Num = Lower::Const(I(0x100));
        #[cfg(not(target_os = "linux"))]
        prop O_SYNC() -> Num = Lower::Const(I(0x80));
        #[cfg(not(target_os = "linux"))]
        prop O_DSYNC() -> Num = Lower::Const(I(0x400000));

        // The file-type bits, which are the same everywhere POSIX reaches.
        prop S_IFMT() -> Num = Lower::Const(I(0o170000));
        prop S_IFREG() -> Num = Lower::Const(I(0o100000));
        prop S_IFDIR() -> Num = Lower::Const(I(0o40000));
        prop S_IFCHR() -> Num = Lower::Const(I(0o20000));
        prop S_IFBLK() -> Num = Lower::Const(I(0o60000));
        prop S_IFIFO() -> Num = Lower::Const(I(0o10000));
        prop S_IFLNK() -> Num = Lower::Const(I(0o120000));
        prop S_IFSOCK() -> Num = Lower::Const(I(0o140000));

        prop S_IRWXU() -> Num = Lower::Const(I(0o700));
        prop S_IRUSR() -> Num = Lower::Const(I(0o400));
        prop S_IWUSR() -> Num = Lower::Const(I(0o200));
        prop S_IXUSR() -> Num = Lower::Const(I(0o100));
        prop S_IRWXG() -> Num = Lower::Const(I(0o70));
        prop S_IRGRP() -> Num = Lower::Const(I(0o40));
        prop S_IWGRP() -> Num = Lower::Const(I(0o20));
        prop S_IXGRP() -> Num = Lower::Const(I(0o10));
        prop S_IRWXO() -> Num = Lower::Const(I(0o7));
        prop S_IROTH() -> Num = Lower::Const(I(0o4));
        prop S_IWOTH() -> Num = Lower::Const(I(0o2));
        prop S_IXOTH() -> Num = Lower::Const(I(0o1));

        // What `copyFileSync` takes. `EXCL` refuses a destination that is
        // already there, and the two `FICLONE` bits ask the filesystem for a
        // reflink: the forced one fails where it cannot and the plain one
        // copies instead.
        prop COPYFILE_EXCL() -> Num = Lower::Const(I(1));
        prop COPYFILE_FICLONE() -> Num = Lower::Const(I(2));
        prop COPYFILE_FICLONE_FORCE() -> Num = Lower::Const(I(4));
        prop UV_FS_COPYFILE_EXCL() -> Num = Lower::Const(I(1));
        prop UV_FS_COPYFILE_FICLONE() -> Num = Lower::Const(I(2));
        prop UV_FS_COPYFILE_FICLONE_FORCE() -> Num = Lower::Const(I(4));
        prop UV_FS_SYMLINK_DIR() -> Num = Lower::Const(I(1));
        prop UV_FS_SYMLINK_JUNCTION() -> Num = Lower::Const(I(2));
        prop UV_DIRENT_UNKNOWN() -> Num = Lower::Const(I(0));
        prop UV_DIRENT_FILE() -> Num = Lower::Const(I(1));
        prop UV_DIRENT_DIR() -> Num = Lower::Const(I(2));
        prop UV_DIRENT_LINK() -> Num = Lower::Const(I(3));
        prop UV_DIRENT_FIFO() -> Num = Lower::Const(I(4));
        prop UV_DIRENT_SOCKET() -> Num = Lower::Const(I(5));
        prop UV_DIRENT_CHAR() -> Num = Lower::Const(I(6));
        prop UV_DIRENT_BLOCK() -> Num = Lower::Const(I(7));
        prop UV_FS_O_FILEMAP() -> Num = Lower::Const(I(0));
        prop UV_FS_O_TEMPORARY() -> Num = Lower::Const(I(0));
        prop UV_FS_O_SHORT_LIVED() -> Num = Lower::Const(I(0));
        prop UV_FS_O_SEQUENTIAL() -> Num = Lower::Const(I(0));
        prop UV_FS_O_RANDOM() -> Num = Lower::Const(I(0));
    }
}

/// The encodings this runtime decodes, which is node's list. `enc_id` in
/// `runtime/buffer.c` holds the same one, and it is repeated here so a
/// misspelling is a compile error naming it rather than a `TypeError` thrown
/// on the line that reads the file.
pub(super) const ENCODINGS: &[&str] = &[
    "ascii", "base64", "base64url", "binary", "hex", "latin1", "ucs-2", "ucs2",
    "utf-16le", "utf-8", "utf16le", "utf8",
];

/// Whether argument `n` names an encoding, as node lets one be given: the
/// string itself, or the `encoding` of an options object.
///
/// `false` is "no encoding", which is what node answers a `Buffer` for. An
/// options object with no `encoding` in it is that too, and so is `null`.
/// Which encoding it is need not be known while compiling: one of node's
/// names held in a value is as good as one written out, and `@types/node`
/// types exactly that as a string result. Whether there is one is another
/// matter where it `decides` the result type, as it does for a read: a name
/// that may also be absent is the union of the two answers there, which
/// nothing here reads, and is refused.
pub(super) fn encoding_arg(r: &dyn Ret, n: usize, what: &str, decides: bool) -> Result<bool, String> {
    let Some(arg) = r.args().get(n) else { return Ok(false) };
    let known = |e: &str| {
        if ENCODINGS.contains(&e.to_ascii_lowercase().as_str()) {
            return Ok(true);
        }
        Err(format!("`{what}` does not know the encoding `{e}`; node's are {}", ENCODINGS.join(", ")))
    };
    // `{ encoding: "utf8" }` and `"utf8"` are the two node accepts, and both
    // are read from what was written: a literal is typed `string` unless
    // something asked for the narrower type.
    if let Some(e) = r.written_opt(n, "encoding").or_else(|| r.written_name(n)) {
        return known(&e);
    }
    let (held, maybe) = match arg.inner() {
        // `null` and `undefined` are node's own spelling of no encoding.
        Ty::Null | Ty::Undef | Ty::Unknown => return Ok(false),
        held @ (Ty::Str | Ty::StrLit(_) | Ty::StrSet(_)) => (held.clone(), arg.is_opt()),
        Ty::Shape(_) | Ty::Iface(_) => match r.option(n, "encoding") {
            Said::Absent => return Ok(false),
            Said::Known(e) => return known(&e),
            Said::Runs(held) => (held, false),
            Said::Maybe(held) => (held, true),
        },
        other => {
            return Err(format!(
                "`{what}` takes an encoding or an options object here, and this is a `{}`",
                r.show(other)
            ))
        }
    };
    match &held {
        Ty::StrLit(e) => known(e)?,
        Ty::StrSet(names) => names.iter().try_for_each(|e| known(e).map(|_| ())).map(|()| true)?,
        other => {
            return Err(format!(
                "`{what}` takes one of node's encodings, and a `{}` may be any text; write it out, \
                 as `\"utf8\"` or `{{ encoding: \"utf8\" }}`, or hold it in a value typed as one",
                r.show(other)
            ))
        }
    };
    if maybe && decides {
        return Err(format!(
            "`{what}` answers a string where it has an encoding and a Buffer where it has none, \
             and an encoding that may be missing as the program runs decides neither; write it \
             out, or hold it in a value typed as always there"
        ));
    }
    Ok(true)
}

/// What `readFileSync` answers, which is node's rule: the bytes as a `Buffer`
/// where nothing said how to read them, and a string where something did.
fn read_file_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    if r.args().is_empty() {
        return Err("`readFileSync` needs a path".into());
    }
    if encoding_arg(r, 1, "readFileSync", true)? {
        return Ok(Ty::Str);
    }
    Ok(Ty::TypedArray(crate::ty::Prim::U8B))
}

/// What a write was handed: one declared parameter cannot say "a string or any
/// typed array", and the two lower to different helpers. Shared with
/// `fs/promises`, so the two halves of `fs` check the same thing.
pub(super) fn write_data(r: &dyn Ret, what: &str) -> Result<(), String> {
    write_data_at(r, 1, what)
}

/// The same, for a surface where the data is not at position one: a
/// `FileHandle` is the path, so its `writeFile` takes the data first.
pub(super) fn write_data_at(r: &dyn Ret, n: usize, what: &str) -> Result<(), String> {
    let Some(data) = r.args().get(n) else {
        return Err(format!("`{what}` needs something to write"));
    };
    match data.inner() {
        Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) => {
            // The encoding is the string's own spelling, so it is read only
            // here; for bytes node ignores it and so does this.
            encoding_arg(r, n + 1, what, false)?;
        }
        Ty::TypedArray(_) | Ty::ArrayBuffer => {}
        other => {
            return Err(format!(
                "`{what}` writes a string or a typed array, and this is a `{other}`"
            ))
        }
    }
    Ok(())
}

/// `writeFileSync` and `appendFileSync` answer nothing, so the rule is here to
/// check rather than to compute.
fn write_file_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    write_data(r, "writeFileSync")?;
    Ok(Ty::Void)
}

/// Which of node's two classes a `stat` answers, read off the options at
/// argument `n`: `BigIntStats` where they say `bigint: true` and `Stats`
/// where they say `false` or nothing.
///
/// Known while compiling, because it is a result type: `size` is a `number`
/// on one and a `bigint` on the other, so a flag the run decides leaves every
/// read of the answer without a type. That is refused by name here. Shared
/// with `fs/promises` and `FileHandle`, so every `stat` there is decides it
/// the same way.
pub(super) fn stats_class(r: &dyn Ret, n: usize, what: &str) -> Result<Ty, String> {
    match r.option(n, "bigint") {
        Said::Known(flag) if flag == "true" => Ok(Ty::BigIntStats),
        Said::Known(_) | Said::Absent => Ok(Ty::Stats),
        Said::Runs(_) | Said::Maybe(_) => Err(format!(
            "`{what}` needs `bigint` as `true` or `false` where this is compiled, written out \
             as `{{ bigint: true }}` or in the type of the options: it decides whether this \
             answers a `Stats` or a `BigIntStats`, which is not a question a value can answer"
        )),
    }
}

/// What `statSync` and `lstatSync` answer: `Stats` or `BigIntStats`, and
/// either of them `| undefined` where the call said not to throw for a path
/// that is not there.
fn stat_sync_ty(r: &dyn Ret, what: &str) -> Result<Ty, String> {
    if r.args().is_empty() {
        return Err(format!("`{what}` needs a path"));
    }
    let stats = stats_class(r, 1, what)?;
    // Whatever is not known to throw may answer nothing, which is the union
    // `@types/node` gives a flag the run decides.
    Ok(match r.option(1, "throwIfNoEntry") {
        Said::Absent => stats,
        Said::Known(flag) if flag == "true" => stats,
        _ => stats.opt(),
    })
}

fn stat_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    stat_sync_ty(r, "statSync")
}

fn lstat_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    stat_sync_ty(r, "lstatSync")
}

fn fstat_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    stats_class(r, 1, "fstatSync")
}

/// What a `readdir` lists: the names, or a `Dirent` each where the options
/// say `withFileTypes: true`. Known while compiling, being a result type, and
/// `@types/node` has no overload for a flag the run decides either.
pub(super) fn listed(r: &dyn Ret, what: &str) -> Result<Ty, String> {
    if r.args().is_empty() {
        return Err(format!("`{what}` needs a path"));
    }
    match r.option(1, "withFileTypes") {
        Said::Known(flag) if flag == "true" => Ok(Ty::Dirent),
        Said::Known(_) | Said::Absent => Ok(Ty::Str),
        Said::Runs(_) | Said::Maybe(_) => Err(format!(
            "`{what}` needs `withFileTypes` as `true` or `false` where this is compiled, written \
             out or in the type of the options: it decides whether this answers names or `Dirent`s"
        )),
    }
}

fn readdir_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    Ok(Ty::Array(Arc::new(listed(r, "readdirSync")?)))
}

/// What a `mkdir` answers: nothing, or under `recursive` the first directory
/// it had to make, which is `undefined` where every one was already there.
/// A flag the run decides may be either, so it is the second.
pub(super) fn made(r: &dyn Ret, what: &str) -> Result<Ty, String> {
    if r.args().is_empty() {
        return Err(format!("`{what}` needs a path"));
    }
    Ok(match r.option(1, "recursive") {
        Said::Absent => Ty::Void,
        Said::Known(flag) if flag == "false" => Ty::Void,
        _ => Ty::Str.opt(),
    })
}

fn mkdir_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    made(r, "mkdirSync")
}

/// What `statfsSync` answers: eight numbers about the filesystem.
fn statfs_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    if r.written_opt(1, "bigint").as_deref() == Some("true") {
        return Err(
            "`bigint: true` answers the same eight numbers as `BigInt`, which is a \
             second record rather than a flag on this one, and is not built here"
                .into(),
        );
    }
    record::ty(r, "StatFs")
}

/// What a `glob` is asked to find: a pattern, an array of them, or a value
/// that is one or the other as the program runs, which is node's own
/// parameter and what a function passing its argument through declares.
pub(super) fn glob_pattern(r: &dyn Ret, what: &str) -> Result<(), String> {
    let strings = Ty::Array(Arc::new(Ty::Str));
    let one = |t: &Ty| {
        matches!(t.inner(), Ty::Str | Ty::StrLit(_) | Ty::StrSet(_))
            || (!t.is_opt() && r.compatible(t, &strings))
    };
    match r.args().first() {
        None => Err(format!("`{what}` needs a pattern")),
        Some(t) if one(t) => Ok(()),
        Some(t)
            if !t.is_opt()
                && r.tagged_members(t.inner())
                    .is_some_and(|members| !members.is_empty() && members.iter().all(one)) =>
        {
            Ok(())
        }
        Some(other) => Err(format!(
            "`{what}` takes a pattern or an array of them, and this is a `{}`",
            r.show(other)
        )),
    }
}

/// What a `glob` answers one of: a path, or a `Dirent` where the options at
/// argument `n` wrote `withFileTypes: true`.
///
/// Written out, for the reason `stats_class` gives: it is a result type. Node's
/// own declarations answer `Dirent[] | string[]` for a flag that arrives as a
/// value, which is a list nothing can be read out of without asking each
/// element what it is, so that spelling is refused by name here.
pub(super) fn glob_elem(r: &dyn Ret, n: usize, what: &str) -> Result<Ty, String> {
    match r.written_opt(n, "withFileTypes").as_deref() {
        Some("true") => return Ok(Ty::Dirent),
        Some(_) => return Ok(Ty::Str),
        None => {}
    }
    if let Some(Ty::Shape(shape)) = r.args().get(n).map(Ty::inner)
        && r.fields_of(*shape).iter().any(|f| f.name == "withFileTypes")
    {
        return Err(format!(
            "`{what}` needs `withFileTypes` written out at the call, as \
             `{{ withFileTypes: true }}`: it decides whether this answers paths or \
             `Dirent`s, which is not a question a value can answer"
        ));
    }
    Ok(Ty::Str)
}

/// What `globSync` answers: the paths, or a `Dirent` each where the call asked
/// for the types.
fn glob_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    glob_pattern(r, "globSync")?;
    Ok(Ty::Array(Arc::new(glob_elem(r, 1, "globSync")?)))
}

/// What `fs.glob`'s callback is typed against after the pattern alone:
/// `(err, matches)` over paths. After an options object it is the check
/// stage's to say, from the overload `tsc` picks, for the reason
/// `dns::lookup_params` gives.
fn glob_params(_: &[Ty], _: &[Ty], _: Option<&Ty>) -> Vec<Ty> {
    let callback = Ty::Fn(Arc::new(crate::ty::FnTy::new(
        vec![
            Ty::Class("Error".into()).opt_with(crate::ty::Nullish::NULL),
            Ty::Array(Arc::new(Ty::Str)),
        ],
        Ty::Never,
    )));
    vec![Ty::Void, callback, Ty::Void]
}

/// `fs.glob`, which answers nothing and hands its callback `(err, matches)`.
fn glob_callback_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    let n = r.args().len();
    let Some(Ty::Fn(callback)) = r.args().last().map(|t| t.inner().clone()) else {
        return Err("`glob` needs its callback, which is its last argument".into());
    };
    glob_pattern(r, "glob")?;
    let elem = if n > 2 { glob_elem(r, 1, "glob")? } else { Ty::Str };
    let handed =
        [Ty::Class("Error".into()).opt_with(crate::ty::Nullish::NULL), Ty::Array(Arc::new(elem))];
    if callback.rest || callback.params.len() > handed.len() {
        return Err("`glob` hands its callback `(err, matches)`, and this one takes more".into());
    }
    for (got, want) in handed.iter().zip(&callback.params) {
        if !r.compatible(got, want) {
            return Err(format!(
                "`glob` hands its callback a `{}` here, and this parameter is a `{}`",
                r.show(got),
                r.show(want)
            ));
        }
    }
    Ok(Ty::Void)
}

/// The times `utimes` and its siblings take: seconds since the epoch, as a
/// number or a numeric string, or a `Date`.
pub(super) fn utimes_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    for t in r.args().iter().skip(1).take(2) {
        if !matches!(t.inner(), Ty::Num | Ty::NumSet(_) | Ty::Date | Ty::Str | Ty::StrLit(_)) {
            return Err(format!("a time here is seconds since the epoch or a `Date`, and this is a `{t}`"));
        }
    }
    Ok(Ty::Void)
}
