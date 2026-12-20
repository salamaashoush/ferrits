//! `ferrits:loop`: core event-loop frame pacing and pumping primitives.
//!
//! Backed by `runtime/frame.c` (`ts_loop_frame_gap`) and `runtime/async.c`
//! (`ts_loop_pump`) in `Component::Core` with zero SDL3/graphics dependency.
//! Works across desktop native, WASI, and `wasm32-browser`.

use super::*;

members! {
    "ferrits:loop" {
        fn frameGap(Num) -> (Promise<Void>) =
            Lower::Rt("ts_loop_frame_gap", &[At(0)]);
        fn pumpLoop(Num) -> Void =
            Lower::Rt("ts_loop_pump", &[At(0)]);
    }
}
