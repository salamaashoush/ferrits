//! `node:fs/promises`. Node spells the promise-returning half of fs as its
//! own module, so this is `import { readFile } from "node:fs/promises"`.
//!
//! node spells the promise-returning half of fs as its own module, so this
//! is `import { readFile } from "node:fs/promises"` and not a property.

use super::*;

members! {
    "fs/promises" {
        // The encoding is required for the same reason it is on readFileSync:
        // node hands back a Buffer without one.
        fn readFile(Str, Str) -> (Promise<Str>) =
            Lower::Rt("ts_read_file_async", &[At(0)]);
    }
}
