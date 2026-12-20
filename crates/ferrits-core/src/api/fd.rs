use super::*;

members! {
    // The descriptor half of `node:fs` asynchronously, which `lib/node/fs.ts`
    // writes node's `fs.open`, `fs.read` and the rest over with the callback on
    // the end. Each answers a promise the pool settles; what node hands its
    // callback beside the count, the buffer it was given, the caller still has.
    "ferrits:internal/fd" {
        fn open(Str, Str, Num) -> (Promise<Num>) =
            Lower::Rt("ts_fd_open_async", &[At(0), At(1), At(2)]);
        fn read(Num, Bytes, Num, Num, Num) -> (Promise<Num>) =
            Lower::Rt("ts_fd_read_async", &[At(0), At(1), At(2), At(3), At(4)]);
        fn write(Num, Bytes, Num, Num, Num) -> (Promise<Num>) =
            Lower::Rt("ts_fd_write_async", &[At(0), At(1), At(2), At(3), At(4)]);
        fn writev(Num, [Bytes], Num) -> (Promise<Num>) =
            Lower::Rt("ts_fd_writev_async", &[At(0), At(1), At(2)]);
        fn close(Num) -> (Promise<Void>) = Lower::Rt("ts_fd_close_async", &[At(0)]);
        fn fsync(Num) -> (Promise<Void>) = Lower::Rt("ts_fd_fsync_async", &[At(0), Const(B(false))]);
        fn fdatasync(Num) -> (Promise<Void>) = Lower::Rt("ts_fd_fsync_async", &[At(0), Const(B(true))]);
    }
}
