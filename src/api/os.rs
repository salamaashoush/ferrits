//! `node:os`.

use super::*;

members! {
    "os" {
        fn platform() -> Str = Lower::Rt("ts_platform", &[]);
    }
}
