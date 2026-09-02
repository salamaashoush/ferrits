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
            Lower::Custom(crate::build::lower::fs::fh_read_file);
        opt1 writeFile(_, _) -> _ from write_file_ty =
            Lower::Custom(crate::build::lower::fs::fh_write_file);
        opt1 appendFile(_, _) -> _ from write_file_ty =
            Lower::Custom(crate::build::lower::fs::fh_append_file);

        fn stat() -> (Promise<Stats>) = Lower::Rt("ts_fh_stat", &[Recv]);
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

        // Declared and not built. `read` and `write` answer
        // `{ bytesRead, buffer }` and `{ bytesWritten, buffer }`, and only the
        // compiler lays an object type out: the runtime cannot build one it
        // was not given. The stream pair and `readLines` need a stream, which
        // is a surface of its own.
        fn read(Self) -> (Promise<Num>) = Lower::Todo;
        fn write(Self) -> (Promise<Num>) = Lower::Todo;
        fn readv(Self) -> (Promise<Num>) = Lower::Todo;
        fn writev(Self) -> (Promise<Num>) = Lower::Todo;
        fn createReadStream() -> (Promise<Void>) = Lower::Todo;
        fn createWriteStream() -> (Promise<Void>) = Lower::Todo;
        fn readLines() -> (Promise<Void>) = Lower::Todo;
        fn readableWebStream() -> (Promise<Void>) = Lower::Todo;
    }
}

/// The same rules as the two halves of `fs`, one argument to the left: a
/// `FileHandle` is the path, so `readFile()` takes only the encoding and
/// `writeFile(data)` only the data.
fn read_file_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    let inner = match super::fs::encoding_arg(r, 0, "readFile")? {
        None => Ty::TypedArray(crate::ty::Prim::U8B),
        Some(_) => Ty::Str,
    };
    Ok(Ty::Promise(Box::new(inner)))
}

fn write_file_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    super::fs::write_data_at(r, 0, "writeFile")?;
    Ok(Ty::Promise(Box::new(Ty::Void)))
}
