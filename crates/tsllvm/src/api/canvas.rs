use super::*;

members! {
    // The raw half of Canvas 2D: what `lib/@tsllvm/canvas/` calls, one line
    // per helper `runtime/canvas.c` exports. The surface a program sees is
    // the standard's `CanvasRenderingContext2D`, which is TypeScript over
    // these, the way `tsllvm:webgpu` is TypeScript over `tsllvm:webgpu/raw`.
    //
    // A colour crosses as one number rather than four, because that is what
    // Skia's `SkColor` is and what the 2D context parses its strings into.
    "tsllvm:canvas/raw" {
        fn context(GPUValue) -> SkiaValue = Lower::Rt("ts_canvas_context", &[At(0)]);
        fn families(SkiaValue) -> Num = Lower::Rt("ts_canvas_families", &[At(0)]);
        fn surface(SkiaValue, GPUValue, Num, Num) -> SkiaValue =
            Lower::Rt("ts_canvas_surface", &[At(0), At(1), At(2), At(3)]);
        fn setFill(SkiaValue, Num) -> Void = Lower::Rt("ts_canvas_set_fill", &[At(0), At(1)]);
        fn setStroke(SkiaValue, Num, Num) -> Void =
            Lower::Rt("ts_canvas_set_stroke", &[At(0), At(1), At(2)]);
        fn setFont(SkiaValue, Str, Num) -> Void =
            Lower::Rt("ts_canvas_set_font", &[At(0), At(1), At(2)]);
        fn clear(SkiaValue, Num) -> Void = Lower::Rt("ts_canvas_clear", &[At(0), At(1)]);
        fn fillRect(SkiaValue, Num, Num, Num, Num) -> Void =
            Lower::Rt("ts_canvas_fill_rect", &[At(0), At(1), At(2), At(3), At(4)]);
        fn strokeRect(SkiaValue, Num, Num, Num, Num) -> Void =
            Lower::Rt("ts_canvas_stroke_rect", &[At(0), At(1), At(2), At(3), At(4)]);
        fn fillCircle(SkiaValue, Num, Num, Num) -> Void =
            Lower::Rt("ts_canvas_fill_circle", &[At(0), At(1), At(2), At(3)]);
        fn fillRoundRect(SkiaValue, Num, Num, Num, Num, Num) -> Void =
            Lower::Rt("ts_canvas_fill_round_rect", &[At(0), At(1), At(2), At(3), At(4), At(5)]);
        fn fillText(SkiaValue, Str, Num, Num) -> Void =
            Lower::Rt("ts_canvas_fill_text", &[At(0), At(1), At(2), At(3)]);
        fn measureText(SkiaValue, Str) -> Num =
            Lower::Rt("ts_canvas_measure_text", &[At(0), At(1)]);
        fn save(SkiaValue) -> Void = Lower::Rt("ts_canvas_save", &[At(0)]);
        fn restore(SkiaValue) -> Void = Lower::Rt("ts_canvas_restore", &[At(0)]);
        fn translate(SkiaValue, Num, Num) -> Void =
            Lower::Rt("ts_canvas_translate", &[At(0), At(1), At(2)]);
        fn rotate(SkiaValue, Num) -> Void = Lower::Rt("ts_canvas_rotate", &[At(0), At(1)]);
        fn scale(SkiaValue, Num, Num) -> Void =
            Lower::Rt("ts_canvas_scale", &[At(0), At(1), At(2)]);
        fn flush(SkiaValue) -> Void = Lower::Rt("ts_canvas_flush", &[At(0)]);
    }
}
