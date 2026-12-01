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
//!
//! Two surfaces over one object. `BigIntStats` is what the same calls answer
//! where `bigint: true` was written, and it reads the fields `Stats` reads as
//! `bigint`s: `ts_stats_big` for the ten integers and `ts_stats_big_ms` for
//! the four times in whole milliseconds.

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

// The nanosecond half is its own list and its own index, because it is four
// fields rather than fourteen. `runtime/fs.c` names the same four in the same
// order. Public for the reason the four above are: the `Date` half of a
// `BigIntStats` is built from these.
pub const ATIME_NS: i64 = 0;
pub const MTIME_NS: i64 = 1;
pub const CTIME_NS: i64 = 2;
pub const BIRTHTIME_NS: i64 = 3;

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
        // The same four times as whole nanoseconds. node has these on
        // `BigIntStats` alone, and they are here as well because node's
        // `Stats` has the four instants and an instant needs them.
        //
        // They are what `atimeInstant` and its three siblings are built on,
        // and those are in `lib/global/temporal/extend.ts` rather than here: a
        // `Temporal.Instant` is an ordinary program class from a `lib/`
        // module, so a row here has no `t!` arm to spell its type with. What
        // that file needs from this one is the nanoseconds, which is a number
        // and is a row.
        prop atimeNs() -> BigInt = Lower::Rt("ts_stats_ns", &[Recv, Const(I(ATIME_NS))]);
        prop mtimeNs() -> BigInt = Lower::Rt("ts_stats_ns", &[Recv, Const(I(MTIME_NS))]);
        prop ctimeNs() -> BigInt = Lower::Rt("ts_stats_ns", &[Recv, Const(I(CTIME_NS))]);
        prop birthtimeNs() -> BigInt =
            Lower::Rt("ts_stats_ns", &[Recv, Const(I(BIRTHTIME_NS))]);
    }

    // What `stat` answers under `bigint: true`. The same object, so the same
    // indices, read with every bit the kernel answered: an inode number is 64
    // bits and `Stats.prototype.ino` above is the 53 of them a double keeps.
    "BigIntStats.prototype" {
        prop dev() -> BigInt = Lower::Rt("ts_stats_big", &[Recv, Const(I(DEV))]);
        prop ino() -> BigInt = Lower::Rt("ts_stats_big", &[Recv, Const(I(INO))]);
        prop mode() -> BigInt = Lower::Rt("ts_stats_big", &[Recv, Const(I(MODE))]);
        prop nlink() -> BigInt = Lower::Rt("ts_stats_big", &[Recv, Const(I(NLINK))]);
        prop uid() -> BigInt = Lower::Rt("ts_stats_big", &[Recv, Const(I(UID))]);
        prop gid() -> BigInt = Lower::Rt("ts_stats_big", &[Recv, Const(I(GID))]);
        prop rdev() -> BigInt = Lower::Rt("ts_stats_big", &[Recv, Const(I(RDEV))]);
        prop size() -> BigInt = Lower::Rt("ts_stats_big", &[Recv, Const(I(SIZE))]);
        prop blksize() -> BigInt = Lower::Rt("ts_stats_big", &[Recv, Const(I(BLKSIZE))]);
        prop blocks() -> BigInt = Lower::Rt("ts_stats_big", &[Recv, Const(I(BLOCKS))]);
        // Whole milliseconds here, where `Stats` carries the fraction: node
        // divides the nanoseconds by a million and a `bigint` has no fraction
        // to keep.
        prop atimeMs() -> BigInt = Lower::Rt("ts_stats_big_ms", &[Recv, Const(I(ATIME_NS))]);
        prop mtimeMs() -> BigInt = Lower::Rt("ts_stats_big_ms", &[Recv, Const(I(MTIME_NS))]);
        prop ctimeMs() -> BigInt = Lower::Rt("ts_stats_big_ms", &[Recv, Const(I(CTIME_NS))]);
        prop birthtimeMs() -> BigInt =
            Lower::Rt("ts_stats_big_ms", &[Recv, Const(I(BIRTHTIME_NS))]);
        prop atimeNs() -> BigInt = Lower::Rt("ts_stats_ns", &[Recv, Const(I(ATIME_NS))]);
        prop mtimeNs() -> BigInt = Lower::Rt("ts_stats_ns", &[Recv, Const(I(MTIME_NS))]);
        prop ctimeNs() -> BigInt = Lower::Rt("ts_stats_ns", &[Recv, Const(I(CTIME_NS))]);
        prop birthtimeNs() -> BigInt =
            Lower::Rt("ts_stats_ns", &[Recv, Const(I(BIRTHTIME_NS))]);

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

        // The whole milliseconds above in a `Date`, which is not always the
        // `Date` a `Stats` of the same file answers: that one rounds the
        // fraction and this one never had it.
        prop atime() -> Date =
            Lower::CustomProp(crate::build::lower::stats::big_atime);
        prop mtime() -> Date =
            Lower::CustomProp(crate::build::lower::stats::big_mtime);
        prop ctime() -> Date =
            Lower::CustomProp(crate::build::lower::stats::big_ctime);
        prop birthtime() -> Date =
            Lower::CustomProp(crate::build::lower::stats::big_birthtime);
    }
}
