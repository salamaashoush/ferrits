//! `node:path`.

use super::*;

members! {
    "path" {
        // join takes any number of segments, so the runtime takes the array
        // and the builder packs them.
        opt1 join(Str, Str, Str, Str) -> Str = Lower::Custom(crate::build::lower::path::join);
        opt1 resolve(Str, Str, Str, Str) -> Str = Lower::Custom(crate::build::lower::path::join);
        opt1 basename(Str, Str) -> Str = Lower::Rt("ts_basename", &[At(0)]);
        fn dirname(Str) -> Str = Lower::Rt("ts_dirname", &[At(0)]);
        fn extname(Str) -> Str = Lower::Rt("ts_extname", &[At(0)]);
    }
}
