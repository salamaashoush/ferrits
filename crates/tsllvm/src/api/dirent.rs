//! What `readdir` answers under `withFileTypes`.
//!
//! Three things: the name, the directory it was found in, and the kind. The
//! kind is the `S_IFMT` bits and the seven questions here read them, exactly as
//! `Stats` does, which is why the two share `ts_*_mode_is`'s shape.
//!
//! **Not a `Stats`.** `readdir` reports the kind with the entry and it costs
//! nothing to keep; a `Stats` for each name would be a syscall per entry for
//! something the directory already said. Where a filesystem does not fill it in
//! -- some answer `DT_UNKNOWN` for everything -- one `lstat` for that entry is
//! what fills the gap, and only that entry pays for it.
//!
//! `path` is not here. Node deprecated it in favour of `parentPath` and node 26
//! answers `undefined` for it, so declaring it would be inventing a property
//! the engine no longer has.

use super::*;

// POSIX's `S_IFMT` kinds, the same numbers `stats.rs` names for the same
// reason: they are settled on every platform this builds for.
const IFIFO: i64 = 0x1000;
const IFCHR: i64 = 0x2000;
const IFDIR: i64 = 0x4000;
const IFBLK: i64 = 0x6000;
const IFREG: i64 = 0x8000;
const IFLNK: i64 = 0xA000;
const IFSOCK: i64 = 0xC000;

members! {
    "Dirent.prototype" {
        prop name() -> Str = Lower::Rt("ts_dirent_name", &[Recv]);
        // The directory it was found in, which under `recursive` is that
        // directory and not the one the walk started at.
        prop parentPath() -> Str = Lower::Rt("ts_dirent_parent", &[Recv]);

        fn isFile() -> Bool = Lower::Rt("ts_dirent_mode_is", &[Recv, Const(I(IFREG))]);
        fn isDirectory() -> Bool =
            Lower::Rt("ts_dirent_mode_is", &[Recv, Const(I(IFDIR))]);
        fn isSymbolicLink() -> Bool =
            Lower::Rt("ts_dirent_mode_is", &[Recv, Const(I(IFLNK))]);
        fn isFIFO() -> Bool = Lower::Rt("ts_dirent_mode_is", &[Recv, Const(I(IFIFO))]);
        fn isSocket() -> Bool =
            Lower::Rt("ts_dirent_mode_is", &[Recv, Const(I(IFSOCK))]);
        fn isCharacterDevice() -> Bool =
            Lower::Rt("ts_dirent_mode_is", &[Recv, Const(I(IFCHR))]);
        fn isBlockDevice() -> Bool =
            Lower::Rt("ts_dirent_mode_is", &[Recv, Const(I(IFBLK))]);
    }
}
