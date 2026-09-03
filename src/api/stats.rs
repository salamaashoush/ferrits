//! What `stat` and `lstat` answer.
//!
//! Fourteen numbers and seven questions about the mode, and none of them needs
//! a helper of its own. A field is `ts_stats_field` with the index the runtime
//! stores it at, and a mode test is `ts_stats_mode_is` with the `S_IFMT` value
//! that names the kind. The constants below are the whole interface between
//! this file and `runtime/fs.c`, which is why they are named on both sides.
//!
//! `atime`, `mtime`, `ctime` and `birthtime` are the same instants as the
//! `*Ms` fields wrapped in a `Date`, which is the one pair of calls here that
//! is not a single helper.

use super::*;

// The order `TsStats` stores them in. `runtime/fs.c` names the same set in the
// same order, and a value read here that is written there is the one thing
// neither side can check for the other.
const DEV: i64 = 0;
const INO: i64 = 1;
const MODE: i64 = 2;
const NLINK: i64 = 3;
const UID: i64 = 4;
const GID: i64 = 5;
const RDEV: i64 = 6;
const SIZE: i64 = 7;
const BLKSIZE: i64 = 8;
const BLOCKS: i64 = 9;
// Public because `src/build/lower/stats.rs` names the same four for the
// `Date` half of them, and one of the two spelling an index of its own is the
// disagreement this table exists to prevent.
pub const ATIME_MS: i64 = 10;
pub const MTIME_MS: i64 = 11;
pub const CTIME_MS: i64 = 12;
pub const BIRTHTIME_MS: i64 = 13;

// POSIX's `S_IFMT` kinds. They are the same numbers on every platform this
// builds for, which is why they can be constants in a table rather than
// something the runtime has to be asked for.
const IFIFO: i64 = 0x1000;
const IFCHR: i64 = 0x2000;
const IFDIR: i64 = 0x4000;
const IFBLK: i64 = 0x6000;
const IFREG: i64 = 0x8000;
const IFLNK: i64 = 0xA000;
const IFSOCK: i64 = 0xC000;

members! {
    "Stats.prototype" {
        prop dev() -> Num = Lower::Rt("ts_stats_field", &[Recv, Const(I(DEV))]);
        prop ino() -> Num = Lower::Rt("ts_stats_field", &[Recv, Const(I(INO))]);
        prop mode() -> Num = Lower::Rt("ts_stats_field", &[Recv, Const(I(MODE))]);
        prop nlink() -> Num = Lower::Rt("ts_stats_field", &[Recv, Const(I(NLINK))]);
        prop uid() -> Num = Lower::Rt("ts_stats_field", &[Recv, Const(I(UID))]);
        prop gid() -> Num = Lower::Rt("ts_stats_field", &[Recv, Const(I(GID))]);
        prop rdev() -> Num = Lower::Rt("ts_stats_field", &[Recv, Const(I(RDEV))]);
        prop size() -> Num = Lower::Rt("ts_stats_field", &[Recv, Const(I(SIZE))]);
        prop blksize() -> Num = Lower::Rt("ts_stats_field", &[Recv, Const(I(BLKSIZE))]);
        prop blocks() -> Num = Lower::Rt("ts_stats_field", &[Recv, Const(I(BLOCKS))]);
        prop atimeMs() -> Num = Lower::Rt("ts_stats_field", &[Recv, Const(I(ATIME_MS))]);
        prop mtimeMs() -> Num = Lower::Rt("ts_stats_field", &[Recv, Const(I(MTIME_MS))]);
        prop ctimeMs() -> Num = Lower::Rt("ts_stats_field", &[Recv, Const(I(CTIME_MS))]);
        prop birthtimeMs() -> Num =
            Lower::Rt("ts_stats_field", &[Recv, Const(I(BIRTHTIME_MS))]);

        fn isFile() -> Bool = Lower::Rt("ts_stats_mode_is", &[Recv, Const(I(IFREG))]);
        fn isDirectory() -> Bool =
            Lower::Rt("ts_stats_mode_is", &[Recv, Const(I(IFDIR))]);
        fn isSymbolicLink() -> Bool =
            Lower::Rt("ts_stats_mode_is", &[Recv, Const(I(IFLNK))]);
        fn isFIFO() -> Bool = Lower::Rt("ts_stats_mode_is", &[Recv, Const(I(IFIFO))]);
        fn isSocket() -> Bool = Lower::Rt("ts_stats_mode_is", &[Recv, Const(I(IFSOCK))]);
        fn isCharacterDevice() -> Bool =
            Lower::Rt("ts_stats_mode_is", &[Recv, Const(I(IFCHR))]);
        fn isBlockDevice() -> Bool =
            Lower::Rt("ts_stats_mode_is", &[Recv, Const(I(IFBLK))]);

        // The same instants as the `*Ms` fields, wrapped in a `Date`. Two
        // calls rather than a helper: the milliseconds are already there and
        // `ts_date_new` is already the wrapper, which is control flow and so a
        // `CustomProp`.
        prop atime() -> Date =
            Lower::CustomProp(crate::build::lower::stats::atime);
        prop mtime() -> Date =
            Lower::CustomProp(crate::build::lower::stats::mtime);
        prop ctime() -> Date =
            Lower::CustomProp(crate::build::lower::stats::ctime);
        prop birthtime() -> Date =
            Lower::CustomProp(crate::build::lower::stats::birthtime);
        // Node 26 answers these as a `Temporal.Instant`. That class is built,
        // in `lib/temporal/`, and a library class is an ordinary program class
        // with no `t!` arm: a row here has no way to spell one yet, which is
        // the same gap `Date.prototype.toTemporalInstant` is waiting on.
        prop atimeInstant() -> Num = Lower::Todo;
        prop mtimeInstant() -> Num = Lower::Todo;
        prop ctimeInstant() -> Num = Lower::Todo;
        prop birthtimeInstant() -> Num = Lower::Todo;
    }
}
