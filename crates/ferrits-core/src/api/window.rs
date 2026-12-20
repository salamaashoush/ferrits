use std::sync::Arc;
use super::*;

fn event(r: &mut dyn Ret) -> Result<Ty, String> {
    Ok(Ty::Opt(Arc::new(record::ty(r, "WindowEvent")?), crate::ty::Nullish::NULL))
}

fn next(r: &mut dyn Ret) -> Result<Ty, String> {
    Ok(Ty::Promise(Arc::new(event(r)?)))
}

fn frame(r: &mut dyn Ret) -> Result<Ty, String> {
    Ok(Ty::Promise(Arc::new(Ty::Opt(Arc::new(record::ty(r, "WindowFrame")?), crate::ty::Nullish::NULL))))
}

fn monitors(r: &mut dyn Ret) -> Result<Ty, String> {
    Ok(Ty::Array(Arc::new(record::ty(r, "WindowMonitor")?)))
}

members! {
    "ferrits:window/raw" {
        fn open(Num, Num, Str, Num, Num) -> Num = Lower::Rt("ts_window_open", &[At(0), At(1), At(2), At(3), At(4)]);
        fn close(Num) -> Void = Lower::Rt("ts_window_close", &[At(0)]);
        fn isOpen(Num) -> Bool = Lower::Rt("ts_window_is_open", &[At(0)]);
        fn dimension(Num, Num) -> Num = Lower::Rt("ts_window_dimension", &[At(0), At(1)]);
        fn flags(Num) -> Num = Lower::Rt("ts_window_flags", &[At(0)]);
        fn backend(Num) -> Str = Lower::Rt("ts_window_backend", &[At(0)]);
        fn capabilities(Num) -> Num = Lower::Rt("ts_window_capabilities", &[At(0)]);
        fn cursor(Num) -> Str = Lower::Rt("ts_window_cursor", &[At(0)]);
        fn setCursor(Num, Str) -> Void = Lower::Rt("ts_window_set_cursor", &[At(0), At(1)]);
        fn monitors(Num) -> [_] from monitors = Lower::Rt("ts_window_monitors", &[At(0), Ops]);
        fn title(Num) -> Str = Lower::Rt("ts_window_title", &[At(0)]);
        fn setTitle(Num, Str) -> Void = Lower::Rt("ts_window_set_title", &[At(0), At(1)]);
        fn action(Num, Num, Num, Num) -> Void = Lower::Rt("ts_window_action", &[At(0), At(1), At(2), At(3)]);
        fn mode(Num, Num, Bool) -> (Promise<Void>) = Lower::Rt("ts_window_mode", &[At(0), At(1), At(2)]);
        fn pollEvent(Num) -> _ from event = Lower::Rt("ts_window_poll_event", &[At(0), Ops]);
        fn nextEvent(Num, (Null<Signal>)) -> _ from next = Lower::Rt("ts_window_next_event", &[At(0), At(1), Ops]);
        fn nextFrame(Num, (Null<Signal>)) -> _ from frame = Lower::Rt("ts_window_next_frame", &[At(0), At(1), Ops]);
        fn ref(Num, Bool) -> Void = Lower::Rt("ts_window_ref", &[At(0), At(1)]);
        fn textInput(Num, Bool, Num, Num, Num, Num, Num) -> Void = Lower::Rt("ts_window_text_input", &[At(0), At(1), At(2), At(3), At(4), At(5), At(6)]);
        fn readClipboard(Num) -> (Promise<Str>) = Lower::Rt("ts_window_read_clipboard", &[At(0)]);
        fn writeClipboard(Num, Str) -> (Promise<Void>) = Lower::Rt("ts_window_write_clipboard", &[At(0), At(1)]);
        // The Gamepad API's pads, read when asked. `gamepadRead` fills the
        // array with one pad's state in the layout `runtime/window_gamepad.c`
        // describes and answers whether a pad holds that index.
        fn gamepadPoll() -> Num = Lower::Rt("ts_window_gamepad_poll", &[]);
        fn gamepadRead(Num, (Prim<F64>)) -> Bool = Lower::Rt("ts_window_gamepad_read", &[At(0), At(1)]);
        fn gamepadId(Num) -> Str = Lower::Rt("ts_window_gamepad_id", &[At(0)]);
        fn gamepadEffects(Num) -> Num = Lower::Rt("ts_window_gamepad_effects", &[At(0)]);
        fn gamepadRumble(Num, Bool, Num, Num, Num, Num, Num) -> Bool =
            Lower::Rt("ts_window_gamepad_rumble", &[At(0), At(1), At(2), At(3), At(4), At(5), At(6)]);
    }
}
