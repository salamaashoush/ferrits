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

use super::*;

members! {
    "fs" {
        // Node hands back a Buffer when no encoding is given, and the encoding
        // is spelled as the set that is actually decoded rather than as
        // `string`: the lowering drops the argument, so without the set
        // `readFileSync(p, "hex")` would be accepted and answer the UTF-8
        // reading of the bytes.
        fn readFileSync(Str, Enc) -> Str = Lower::Rt("ts_read_file", &[At(0)]);
        fn writeFileSync(Str, Str) -> Void =
            Lower::Rt("ts_write_file", &[At(0), At(1), Const(B(false))]);
        fn appendFileSync(Str, Str) -> Void =
            Lower::Rt("ts_write_file", &[At(0), At(1), Const(B(true))]);
        fn existsSync(Str) -> Bool = Lower::Rt("ts_exists", &[At(0)]);
        fn readdirSync(Str) -> [Str] = Lower::Rt("ts_readdir", &[At(0)]);

        // `{ recursive: true }` is read at the call, because it decides which
        // of two behaviours this is rather than being carried into one: node
        // without it reports EEXIST, and this used to pass `true` always and
        // so never did.
        opt1 mkdirSync(Str, Opts) -> Void =
            Lower::Custom(crate::build::lower::fs::mkdir);
        fn unlinkSync(Str) -> Void = Lower::Rt("ts_unlink", &[At(0)]);
        fn rmdirSync(Str) -> Void = Lower::Rt("ts_rmdir", &[At(0)]);
        // `recursive` and `force`, both read at the call and for the same
        // reason: without the first a directory is node's own `EISDIR` error,
        // and without the second a missing path is `ENOENT` rather than
        // nothing at all.
        opt1 rmSync(Str, Opts) -> Void = Lower::Custom(crate::build::lower::fs::rm);

        fn statSync(Str) -> Stats = Lower::Rt("ts_stat", &[At(0), Const(B(false))]);
        fn lstatSync(Str) -> Stats = Lower::Rt("ts_stat", &[At(0), Const(B(true))]);
        // The mode defaults to `F_OK`, which asks only whether the path is
        // there.
        opt1 accessSync(Str, Num) -> Void =
            Lower::Rt("ts_access", &[At(0), AtOr(1, F(0.0))]);
        fn renameSync(Str, Str) -> Void = Lower::Rt("ts_rename", &[At(0), At(1)]);
        fn copyFileSync(Str, Str) -> Void =
            Lower::Rt("ts_copy_file", &[At(0), At(1)]);
        fn cpSync(Str, Str) -> Void = Lower::Rt("ts_cp", &[At(0), At(1)]);
        fn chmodSync(Str, Num) -> Void = Lower::Rt("ts_chmod", &[At(0), At(1)]);
        fn chownSync(Str, Num, Num) -> Void =
            Lower::Rt("ts_chown", &[At(0), At(1), At(2), Const(B(false))]);
        fn lchownSync(Str, Num, Num) -> Void =
            Lower::Rt("ts_chown", &[At(0), At(1), At(2), Const(B(true))]);
        fn linkSync(Str, Str) -> Void =
            Lower::Rt("ts_link", &[At(0), At(1), Const(B(false))]);
        fn symlinkSync(Str, Str) -> Void =
            Lower::Rt("ts_link", &[At(0), At(1), Const(B(true))]);
        fn readlinkSync(Str) -> Str = Lower::Rt("ts_readlink", &[At(0)]);
        fn realpathSync(Str) -> Str = Lower::Rt("ts_realpath", &[At(0)]);
        opt1 truncateSync(Str, Num) -> Void =
            Lower::Rt("ts_truncate", &[At(0), AtOr(1, F(0.0))]);
        // Seconds since the epoch, which is what node takes when it is handed
        // numbers rather than dates.
        fn utimesSync(Str, Num, Num) -> Void =
            Lower::Rt("ts_utimes", &[At(0), At(1), At(2), Const(B(false))]);
        fn lutimesSync(Str, Num, Num) -> Void =
            Lower::Rt("ts_utimes", &[At(0), At(1), At(2), Const(B(true))]);
        fn mkdtempSync(Str) -> Str = Lower::Rt("ts_mkdtemp", &[At(0)]);

        // The descriptor half. `openSync` answers a number, which is what
        // node's sync surface is written against.
        opt1 openSync(Str, Str) -> Num =
            Lower::Rt("ts_open_sync", &[At(0), AtOr(1, S("r"))]);
        fn closeSync(Num) -> Void = Lower::Rt("ts_close_sync", &[At(0)]);
        fn fstatSync(Num) -> Stats = Lower::Rt("ts_fstat_sync", &[At(0)]);
        opt1 ftruncateSync(Num, Num) -> Void =
            Lower::Rt("ts_ftruncate_sync", &[At(0), AtOr(1, F(0.0))]);
        fn fsyncSync(Num) -> Void =
            Lower::Rt("ts_fsync_sync", &[At(0), Const(B(false))]);
        fn fdatasyncSync(Num) -> Void =
            Lower::Rt("ts_fsync_sync", &[At(0), Const(B(true))]);
        // `position` defaults to -1, which is node's `null`: read from
        // wherever the descriptor is rather than from a fixed offset.
        opt2 readSync(Num, Bytes, Num, Num, Num) -> Num =
            Lower::Rt("ts_read_sync",
                      &[At(0), At(1), AtOr(2, F(0.0)), AtOr(3, F(0.0)), AtOr(4, F(-1.0))]);
        opt2 writeSync(Num, Bytes, Num, Num, Num) -> Num =
            Lower::Rt("ts_write_sync",
                      &[At(0), At(1), AtOr(2, F(0.0)), AtOr(3, F(0.0)), AtOr(4, F(-1.0))]);

        // Declared and not built, each for a reason that is not effort.
        //
        // These four answer an iterator over objects the compiler would have
        // to lay out, or watch a path and deliver events for it, which needs
        // the platform's own notification interface behind a surface nothing
        // here has yet.
        fn opendirSync(Str) -> Void = Lower::Todo;
        fn globSync(Str) -> [Str] = Lower::Todo;
        fn watch(Str) -> Void = Lower::Todo;
        fn watchFile(Str) -> Void = Lower::Todo;
        fn unwatchFile(Str) -> Void = Lower::Todo;
        // A second `Stats`-shaped type, for the filesystem rather than a file.
        fn statfsSync(Str) -> Void = Lower::Todo;
        // macOS alone has this, and node refuses it everywhere else.
        fn lchmodSync(Str, Num) -> Void = Lower::Todo;
        // Streams over a file, which is the readable and writable pair rather
        // than a call: the stream machinery is built and the file source that
        // feeds it is not.
        fn createReadStream(Str) -> Void = Lower::Todo;
        fn createWriteStream(Str) -> Void = Lower::Todo;
        // The callback forms of everything above, which node keeps for
        // compatibility and documents as the ones not to use. `fs/promises`
        // is the same surface and is built.
        fn readFile(Str, Str) -> Void = Lower::Todo;
        fn writeFile(Str, Str, Str) -> Void = Lower::Todo;
        fn readdir(Str, Str) -> Void = Lower::Todo;
        fn stat(Str, Str) -> Void = Lower::Todo;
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

        // What `copyFile` takes, which this does not read yet: the copy is
        // always the plain one. Declared so the name resolves to the number
        // node gives it rather than to nothing.
        prop COPYFILE_EXCL() -> Num = Lower::Const(I(1));
        prop COPYFILE_FICLONE() -> Num = Lower::Const(I(2));
        prop COPYFILE_FICLONE_FORCE() -> Num = Lower::Const(I(4));
    }
}
