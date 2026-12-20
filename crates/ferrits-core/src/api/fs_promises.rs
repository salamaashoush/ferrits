//! `node:fs/promises`. Node spells the promise-returning half of fs as its
//! own module, so this is `import { readFile } from "node:fs/promises"`.
//!
//! Every one of these is the same shape and the sameness is the point: a plain
//! C struct across the boundary, the syscall on a pool thread, and the counted
//! value built in the completion on the loop thread. The rule is in `pool.h`
//! and it is not advisory, so none of them needs anything here beyond a line.
//!
//! The message a rejection carries is node's, which is libuv's error table
//! rather than `strerror`'s, and the syscall it names is node's too: `truncate`
//! reports against `open`, `readdir` against `scandir`, `utimes` against
//! `utime`, and `rm` and `cp` raise errors of node's own when handed a
//! directory. Those are the arguments the table passes that the source never
//! wrote.

use std::sync::Arc;
use super::*;

// Which error a failure is reported as, for the two calls that do not simply
// pass the syscall's through. `runtime/fs.c` names the same two.
const RM_DIR: i64 = 1;
const CP_DIR: i64 = 2;

members! {
    "fs/promises" {
        // The same three shapes as the sync half in `fs`, promised: a
        // `Buffer` where no encoding was asked for, a string where one was,
        // and a string or any typed array to write. The rules are that file's,
        // so the two halves of `fs` cannot come to disagree about what node
        // does.
        opt1 readFile(Str, _) -> _ from read_file_ty =
            Lower::Args(crate::build::lower::fs::read_file_async);
        opt2 writeFile(Str, _, _) -> _ from write_file_ty =
            Lower::Args(crate::build::lower::fs::write_file_async);
        opt2 appendFile(Str, _, _) -> _ from write_file_ty =
            Lower::Args(crate::build::lower::fs::append_file_async);

        fn unlink(Str) -> (Promise<Void>) = Lower::Rt("ts_unlink_async", &[At(0)]);
        // Not `unlink` under another name: node stats first, so a missing path
        // is reported against `lstat`, and a directory is refused with an
        // error of node's own rather than the syscall's. The two flags are
        // the sync half's.
        opt1 rm(Str, Opts) -> (Promise<Void>) bag RmOptions =
            Lower::Args(crate::build::lower::fs::rm_async);
        fn rmdir(Str) -> (Promise<Void>) = Lower::Rt("ts_rmdir_async", &[At(0)]);
        // Without `recursive` node reports EEXIST rather than swallowing it.
        opt1 mkdir(Str, Opts) -> _ from mkdir_ty bag MkdirOptions =
            Lower::Args(crate::build::lower::fs::mkdir_async);
        fn access(Str) -> (Promise<Void>) = Lower::Rt("ts_access_async", &[At(0)]);
        fn rename(Str, Str) -> (Promise<Void>) =
            Lower::Rt("ts_rename_async", &[At(0), At(1)]);
        fn copyFile(Str, Str) -> (Promise<Void>) =
            Lower::Rt("ts_copy_file_async", &[At(0), At(1)]);
        // `cp` is `copyFile` that stats first, so a directory is refused the
        // way node refuses it rather than however `open` happens to fail.
        opt2 cp(Str, Str, Opts) -> (Promise<Void>) bag CpOptions =
            Lower::Args(crate::build::lower::fs::cp_async);
        // Node's order, which is `scandir`'s: the names are sorted with
        // `strcmp` rather than handed back in the order the directory kept
        // them, and the error names `scandir` for the same reason.
        // The same two options as the sync half, and the same walk under them.
        opt1 readdir(Str, Opts) -> _ from readdir_ty bag ReaddirOptions =
            Lower::Args(crate::build::lower::fs::readdir_async);

        // The metadata half. `lstat` is the same call with the link followed
        // or not, which is one flag. `{ bigint: true }` answers a
        // `BigIntStats` and is known while compiling for the reason the sync
        // half's is; the declared result is the one a call with no options
        // answers, which is what each held as a value answers too.
        opt1 stat(Str, Opts) -> (Promise<Stats>) from stat_ty =
            Lower::Args(crate::build::lower::fs::stat_async);
        opt1 lstat(Str, Opts) -> (Promise<Stats>) from lstat_ty =
            Lower::Args(crate::build::lower::fs::lstat_async);
        // What filesystem a path is on, promised. Same eight numbers.
        fn statfs(Str) -> _ from statfs_ty =
            Lower::Rt("ts_statfs_async", &[At(0), Ops]);

        // The flags are node's own spelling: "r", "w", "a", "r+", and the rest
        // of the set `fs.open` takes.
        fn open(Str, Str) -> (Promise<FileHandle>) =
            Lower::Rt("ts_open_async", &[At(0), At(1)]);

        fn chmod(Str, Num) -> (Promise<Void>) =
            Lower::Rt("ts_chmod_async", &[At(0), At(1)]);
        fn chown(Str, Num, Num) -> (Promise<Void>) =
            Lower::Rt("ts_chown_async", &[At(0), At(1), At(2), Const(B(false))]);
        fn lchown(Str, Num, Num) -> (Promise<Void>) =
            Lower::Rt("ts_chown_async", &[At(0), At(1), At(2), Const(B(true))]);
        fn link(Str, Str) -> (Promise<Void>) =
            Lower::Rt("ts_link_async", &[At(0), At(1), Const(B(false))]);
        opt2 symlink(Str, Str, (Opt<Str>)) -> (Promise<Void>) =
            Lower::Rt("ts_link_async", &[At(0), At(1), Const(B(true))]);
        fn readlink(Str) -> (Promise<Str>) =
            Lower::Rt("ts_readlink_async", &[At(0)]);
        fn realpath(Str) -> (Promise<Str>) =
            Lower::Rt("ts_realpath_async", &[At(0)]);
        // Node opens the path and truncates the descriptor, so a failure here
        // is reported against `open` rather than against `truncate`.
        fn truncate(Str, Num) -> (Promise<Void>) =
            Lower::Rt("ts_truncate_async", &[At(0), AtOr(1, F(0.0))]);
        // Seconds since the epoch, or a `Date`, which node reads as its
        // milliseconds over a thousand.
        fn utimes(Str, _, _) -> (Promise<Void>) from utimes_promise_ty =
            Lower::Args(crate::build::lower::fs::utimes_async);
        fn lutimes(Str, _, _) -> (Promise<Void>) from utimes_promise_ty =
            Lower::Args(crate::build::lower::fs::lutimes_async);
        // Six `X`s are appended to the prefix and the directory that was made
        // is what comes back.
        fn mkdtemp(Str) -> (Promise<Str>) = Lower::Rt("ts_mkdtemp_async", &[At(0)]);

        // The same handle `opendirSync` answers, opened on a pool thread. Its
        // options are refused by name for the reasons the synchronous half
        // gives.
        opt1 opendir(Str, Opts) -> (Promise<Dir>) =
            Lower::Args(crate::build::lower::fs::opendir_async);
        // An async generator over the walk `globSync` makes, each read of
        // the tree on a pool thread. Nothing happens until the first step,
        // which is node's: its generator builds its matchers in its body, so
        // a pattern that will not compile rejects that step and not the call.
        opt1 glob(_, _) -> _ from glob_ty =
            Lower::Custom(crate::build::lower::fs::glob_iter);
    }

    "fs/promises.constants" {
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

        prop COPYFILE_EXCL() -> Num = Lower::Const(I(1));
        prop COPYFILE_FICLONE() -> Num = Lower::Const(I(2));
        prop COPYFILE_FICLONE_FORCE() -> Num = Lower::Const(I(4));
    }
}

/// What `readFile` answers, which is `readFileSync`'s answer in a promise.
/// The rule that decides it is `fs`'s, so the two halves agree by
/// construction rather than by review.
fn read_file_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    let named = super::fs::encoding_arg(r, 1, "readFile", true)?;
    let inner = if named { Ty::Str } else { Ty::TypedArray(crate::ty::Prim::U8B) };
    Ok(Ty::Promise(Arc::new(inner)))
}

fn write_file_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    super::fs::write_data(r, "writeFile")?;
    Ok(Ty::Promise(Arc::new(Ty::Void)))
}

/// What `glob` answers: an async iterator over the paths, or over a `Dirent`
/// each where the call asked for the types.
fn glob_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    super::fs::glob_pattern(r, "glob")?;
    Ok(Ty::AsyncGen(Arc::new(super::fs::glob_elem(r, 1, "glob")?)))
}

/// What `readdir` answers, which is `readdirSync`'s answer in a promise.
fn readdir_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    Ok(Ty::Promise(Arc::new(Ty::Array(Arc::new(super::fs::listed(r, "readdir")?)))))
}

/// What `mkdir` answers, which is `mkdirSync`'s answer in a promise.
fn mkdir_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    Ok(Ty::Promise(Arc::new(super::fs::made(r, "mkdir")?)))
}

/// What `stat` and `lstat` answer, which is the sync half's class in a
/// promise.
fn stat_promise_ty(r: &dyn Ret, what: &str) -> Result<Ty, String> {
    if r.args().is_empty() {
        return Err(format!("`{what}` needs a path"));
    }
    Ok(Ty::Promise(Arc::new(super::fs::stats_class(r, 1, what)?)))
}

fn stat_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    stat_promise_ty(r, "stat")
}

fn lstat_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    stat_promise_ty(r, "lstat")
}

/// What `statfs` answers, which is `statfsSync`'s answer in a promise.
fn statfs_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    Ok(Ty::Promise(Arc::new(record::ty(r, "StatFs")?)))
}

fn utimes_promise_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    super::fs::utimes_ty(r)?;
    Ok(Ty::Promise(Arc::new(Ty::Void)))
}
