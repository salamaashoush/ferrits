//! `globalThis`, which names the global object.
//!
//! Reaching a binding through it is a property read by a name, so it needs the
//! dynamic tier for anything but the members already reachable directly.

use super::*;

members! {
    "globalThis" {
        fn valueOf() -> Str = Lower::Todo;
    }
}
