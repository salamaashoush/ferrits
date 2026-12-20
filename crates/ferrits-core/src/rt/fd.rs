use super::{Flag, Rt, f, rt};

/// The descriptor operations `lib/node/fs.ts` reaches through
/// `ferrits:internal/fd`: `runtime/fs.c`'s pool work over a bare descriptor.
/// The two over a buffer check its range first, which is a `RangeError` and
/// so unwinds.
pub(super) static MEMBERS: &[Rt] = &[
    rt("ts_fd_open_async", "ptr", &["ptr", "ptr", "double"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_fd_read_async", "ptr", &["double", "ptr", "double", "double", "double"], Flag::LOOP),
    rt("ts_fd_write_async", "ptr", &["double", "ptr", "double", "double", "double"], Flag::LOOP),
    rt("ts_fd_writev_async", "ptr", &["double", "ptr", "double"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_fd_close_async", "ptr", &["double"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_fd_fsync_async", "ptr", &["double", "i32"], f(Flag::NOUNWIND, Flag::LOOP)),
];
