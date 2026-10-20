//! What `open` answers.
//!
//! A descriptor with an owner. `close` gives it back and dropping the last
//! reference closes it too, so a handle cannot outlive its file the way a bare
//! number can, and a program that forgets to close one does not leak a
//! descriptor per call.
//!
//! Every method here goes to the pool the same way the module-level functions
//! do, and the operations that take a path there take a descriptor here, which
//! is the whole difference.

use std::sync::Arc;
use super::*;

members! {
    "FileHandle.prototype" {
        // The descriptor itself, which node exposes and a program may want to
        // print. Reading it does not hand ownership over.
        prop fd() -> Num = Lower::Rt("ts_fh_fd", &[Recv]);

        // Closing twice is not an error under node, and the second one
        // resolves, so this answers the same either way.
        fn close() -> (Promise<Void>) = Lower::Rt("ts_fh_close", &[Recv]);

        // The same three answers the two halves of `fs` give, from a
        // descriptor rather than from a path: a `Buffer` where no encoding was
        // asked for, a string where one was, and a string or any typed array
        // to write. The arguments are one to the left of `fs`'s, the path
        // being the receiver.
        opt0 readFile(_) -> _ from read_file_ty =
            Lower::Args(crate::build::lower::fs::fh_read_file);
        opt1 writeFile(_, _) -> _ from write_file_ty =
            Lower::Args(crate::build::lower::fs::fh_write_file);
        opt1 appendFile(_, _) -> _ from write_file_ty =
            Lower::Args(crate::build::lower::fs::fh_append_file);

        // `{ bigint: true }` answers a `BigIntStats`, known while compiling as
        // `fs`'s own is.
        opt0 stat(Opts) -> _ from stat_ty =
            Lower::Args(crate::build::lower::fs::fh_stat);
        fn truncate(Num) -> (Promise<Void>) =
            Lower::Rt("ts_fh_truncate", &[Recv, At(0)]);
        fn chmod(Num) -> (Promise<Void>) = Lower::Rt("ts_fh_chmod", &[Recv, At(0)]);
        fn chown(Num, Num) -> (Promise<Void>) =
            Lower::Rt("ts_fh_chown", &[Recv, At(0), At(1)]);
        fn utimes(Num, Num) -> (Promise<Void>) =
            Lower::Rt("ts_fh_utimes", &[Recv, At(0), At(1)]);
        fn sync() -> (Promise<Void>) =
            Lower::Rt("ts_fh_sync", &[Recv, Const(B(false))]);
        fn datasync() -> (Promise<Void>) =
            Lower::Rt("ts_fh_sync", &[Recv, Const(B(true))]);

        // The positioned four. Each answers the count and the buffer the
        // bytes went into or came out of, which is a record: the runtime is
        // handed the counting operations for a layout the compiler owns and
        // writes the two fields, exactly as `statfs` does.
        //
        // `offset` is where in the buffer to start, `length` how much, and
        // `position` where in the file, `null` meaning wherever the descriptor
        // is. The two defaults are node's: the whole of the buffer from the
        // offset, and the current position.
        // All four are `Custom` because their defaults are not constants the
        // table can spell: the length defaults to what is left of the buffer
        // past the offset, and the position defaults to `null`, which is
        // wherever the descriptor is rather than a number. A string and a
        // buffer also take their arguments in different orders, which is
        // node's shape rather than a choice here.
        opt1 read(Buffer, Num, Num, (Null<Num>)) -> _ from read_ty =
            Lower::Custom(crate::build::lower::fs::fh_moved);
        opt1 write(_, _, _, (Null<Num>)) -> _ from write_ty =
            Lower::Custom(crate::build::lower::fs::fh_moved);
        opt1 readv([Buffer], (Null<Num>)) -> _ from readv_ty =
            Lower::Custom(crate::build::lower::fs::fh_moved);
        opt1 writev([Buffer], (Null<Num>)) -> _ from writev_ty =
            Lower::Custom(crate::build::lower::fs::fh_moved);
        // The same two `fs` answers for a path, from the descriptor this
        // handle holds. The descriptor is **taken**: node's `fh.fd` is `-1`
        // after one of these, every later operation on the handle is node's
        // own "file closed", and `fh.close()` resolves having nothing left to
        // close. The read half also starts where the handle is rather than at
        // the beginning, which is node's answer and what a `read` before it
        // can move.
        opt0 createReadStream(Opts) -> (Readable<Buffer>) =
            Lower::Custom(crate::build::lower::fs::fh_read_stream);
        opt0 createWriteStream(Opts) -> (Writable<Buffer>) =
            Lower::Custom(crate::build::lower::fs::fh_write_stream);
        fn readLines() -> (Promise<Void>) = Lower::Todo;
        fn readableWebStream() -> (Promise<Void>) = Lower::Todo;
    }
}

/// The same rules as the two halves of `fs`, one argument to the left: a
/// `FileHandle` is the path, so `readFile()` takes only the encoding and
/// `writeFile(data)` only the data.
fn read_file_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    let named = super::fs::encoding_arg(r, 0, "readFile", true)?;
    let inner = if named { Ty::Str } else { Ty::TypedArray(crate::ty::Prim::U8B) };
    Ok(Ty::Promise(Arc::new(inner)))
}

fn write_file_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    super::fs::write_data_at(r, 0, "writeFile")?;
    Ok(Ty::Promise(Arc::new(Ty::Void)))
}

fn stat_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    Ok(Ty::Promise(Arc::new(super::fs::stats_class(r, 0, "stat")?)))
}

/// `{ bytesRead, buffer }` and its three siblings, in a promise.
fn read_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    moved(r, "FhRead")
}

fn readv_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    moved(r, "FhReadv")
}

fn writev_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    moved(r, "FhWritev")
}

/// Which of the two `write` is, which is what its first argument says: a
/// string answers the string it wrote and bytes answer the buffer.
fn write_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    let Some(t) = r.args().first() else {
        return Err("`write` needs something to write".into());
    };
    match t.inner() {
        Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) => moved(r, "FhWriteText"),
        Ty::TypedArray(_) => moved(r, "FhWrite"),
        other => Err(format!("`write` takes a string or a buffer, got `{other}`")),
    }
}

fn moved(r: &mut dyn Ret, name: &str) -> Result<Ty, String> {
    Ok(Ty::Promise(Arc::new(super::record::ty(r, name)?)))
}
