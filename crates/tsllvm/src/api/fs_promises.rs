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
            Lower::Custom(crate::build::lower::fs::read_file_async);
        opt2 writeFile(Str, _, _) -> _ from write_file_ty =
            Lower::Custom(crate::build::lower::fs::write_file_async);
        opt2 appendFile(Str, _, _) -> _ from write_file_ty =
            Lower::Custom(crate::build::lower::fs::append_file_async);

        fn unlink(Str) -> (Promise<Void>) = Lower::Rt("ts_unlink_async", &[At(0)]);
        // Not `unlink` under another name: node stats first, so a missing path
        // is reported against `lstat`, and a directory is refused with an
        // error of node's own rather than the syscall's. The two flags are read
        // at the call for the reason the sync half's are: each picks between
        // behaviours rather than being carried into one.
        opt1 rm(Str, Opts) -> (Promise<Void>) =
            Lower::Custom(crate::build::lower::fs::rm_async);
        fn rmdir(Str) -> (Promise<Void>) = Lower::Rt("ts_rmdir_async", &[At(0)]);
        // Without `recursive` node reports EEXIST rather than swallowing it.
        opt1 mkdir(Str, Opts) -> (Promise<Void>) =
            Lower::Custom(crate::build::lower::fs::mkdir_async);
        fn access(Str) -> (Promise<Void>) = Lower::Rt("ts_access_async", &[At(0)]);
        fn rename(Str, Str) -> (Promise<Void>) =
            Lower::Rt("ts_rename_async", &[At(0), At(1)]);
        fn copyFile(Str, Str) -> (Promise<Void>) =
            Lower::Rt("ts_copy_file_async", &[At(0), At(1)]);
        // `cp` is `copyFile` that stats first, so a directory is refused the
        // way node refuses it rather than however `open` happens to fail.
        opt2 cp(Str, Str, Opts) -> (Promise<Void>) =
            Lower::Custom(crate::build::lower::fs::cp_async);
        // Node's order, which is `scandir`'s: the names are sorted with
        // `strcmp` rather than handed back in the order the directory kept
        // them, and the error names `scandir` for the same reason.
        // The same two options as the sync half, and the same walk under them.
        opt1 readdir(Str, Opts) -> _ from readdir_ty =
            Lower::Custom(crate::build::lower::fs::readdir_async);

        // The metadata half. `lstat` is the same call with the link followed
        // or not, which is one flag. `{ bigint: true }` answers a
        // `BigIntStats` and is read at the call for the reason the sync
        // half's is; the declared result is the one a call with no options
        // answers, which is what each is read as a value.
        opt1 stat(Str, Opts) -> (Promise<Stats>) from stat_ty
            value crate::build::lower::fs::stat_value =
            Lower::Custom(crate::build::lower::fs::stat_async);
        opt1 lstat(Str, Opts) -> (Promise<Stats>) from lstat_ty
            value crate::build::lower::fs::lstat_value =
            Lower::Custom(crate::build::lower::fs::lstat_async);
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
            Lower::Custom(crate::build::lower::fs::utimes_async);
        fn lutimes(Str, _, _) -> (Promise<Void>) from utimes_promise_ty =
            Lower::Custom(crate::build::lower::fs::lutimes_async);
        // Six `X`s are appended to the prefix and the directory that was made
        // is what comes back.
        fn mkdtemp(Str) -> (Promise<Str>) = Lower::Rt("ts_mkdtemp_async", &[At(0)]);

        // Declared and not built, each for a reason the compiler would have to
        // grow something to remove. A program reaching one is told which
        // member is missing, by name.
        //
        // `watch` needs the platform's own notification interface, `inotify`
        // here and `kqueue` on Darwin, behind a surface nothing here has.
        //
        // `glob` answers an async iterator over strings, and the shape is no
        // longer what stops it: `opendir` used to be refused beside it for the
        // same reason and is built, so a counted handle a `for await` steps is
        // a thing the runtime hands back now. What stops it is the walk.
        // `ts_glob` keeps its queue, its compiled patterns and the buffer
        // those patterns point into as locals of one call, and stepping it
        // means lifting every one of them onto the heap and through the pool.
        // That is the function `ROADMAP.md` records a use-after-free in when
        // its queue reallocated, and `globSync` is 4 ms against node's 45, so
        // the async form is worth having and is not worth having by accident.
        //
        // `lchmod` exists on macOS alone and node itself refuses it elsewhere.
        // `constants` is a namespace of numbers rather than a function.
        // Node 26's addition. It answers `{ path, remove }` with an
        // `asyncDispose` beside them, so it needs an object layout the
        // compiler would have to build and a `using` to be worth having.
        fn mkdtempDisposable(Str) -> (Promise<Void>) = Lower::Todo;
        // The same handle `opendirSync` answers, opened on a pool thread. Its
        // options are refused by name for the reasons the synchronous half
        // gives.
        opt1 opendir(Str, Opts) -> (Promise<Dir>) =
            Lower::Custom(crate::build::lower::fs::opendir_async);
        fn glob(Str) -> (Promise<Void>) = Lower::Todo;
        fn watch(Str) -> (Promise<Void>) = Lower::Todo;
        fn lchmod(Str, Num) -> (Promise<Void>) = Lower::Todo;
        prop constants() -> Num = Lower::Todo;
    }
}

/// What `readFile` answers, which is `readFileSync`'s answer in a promise.
/// The rule that decides it is `fs`'s, so the two halves agree by
/// construction rather than by review.
fn read_file_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    let inner = match super::fs::encoding_arg(r, 1, "readFile")? {
        None => Ty::TypedArray(crate::ty::Prim::U8B),
        Some(_) => Ty::Str,
    };
    Ok(Ty::Promise(Box::new(inner)))
}

fn write_file_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    super::fs::write_data(r, "writeFile")?;
    Ok(Ty::Promise(Box::new(Ty::Void)))
}

/// What `readdir` answers, which is `readdirSync`'s answer in a promise.
fn readdir_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    if r.args().is_empty() {
        return Err("`readdir` needs a path".into());
    }
    let elem = match r.written_opt(1, "withFileTypes").as_deref() {
        Some("true") => Ty::Dirent,
        _ => Ty::Str,
    };
    Ok(Ty::Promise(Box::new(Ty::Array(Box::new(elem)))))
}

/// What `stat` and `lstat` answer, which is the sync half's class in a
/// promise.
fn stat_promise_ty(r: &dyn Ret, what: &str) -> Result<Ty, String> {
    if r.args().is_empty() {
        return Err(format!("`{what}` needs a path"));
    }
    Ok(Ty::Promise(Box::new(super::fs::stats_class(r, 1, what)?)))
}

fn stat_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    stat_promise_ty(r, "stat")
}

fn lstat_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    stat_promise_ty(r, "lstat")
}

/// What `statfs` answers, which is `statfsSync`'s answer in a promise.
fn statfs_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    Ok(Ty::Promise(Box::new(record::ty(r, "StatFs")?)))
}

fn utimes_promise_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    super::fs::utimes_ty(r)?;
    Ok(Ty::Promise(Box::new(Ty::Void)))
}
