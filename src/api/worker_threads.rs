//! `node:worker_threads`, which is the shared-nothing half of the
//! parallelism decision: one loop per thread sharing no heap needs none of the
//! whole-program sharing analysis stage 7 of `NEXT-CONCURRENCY.md` wants.

use super::*;

members! {
    "worker_threads" {
        fn isMainThread() -> Bool = Lower::Todo;
        fn postMessage(Str) -> Void = Lower::Todo;
    }
}
