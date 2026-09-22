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
        fn forgetTextures(SkiaValue) -> Void = Lower::Rt("ts_canvas_forget_textures", &[At(0)]);

        // The path half. Every one takes the canvas and a path that may be
        // absent: the standard's members come in pairs, one using the
        // context's own path and one taking a `Path2D`, and both are this
        // call with the second handle there or not.
        fn path() -> SkiaValue = Lower::Rt("ts_canvas_path", &[]);
        fn beginPath(SkiaValue) -> Void = Lower::Rt("ts_canvas_begin_path", &[At(0)]);
        fn moveTo((Null<SkiaValue>), (Null<SkiaValue>), Num, Num) -> Void =
            Lower::Rt("ts_canvas_move_to", &[At(0), At(1), At(2), At(3)]);
        fn lineTo((Null<SkiaValue>), (Null<SkiaValue>), Num, Num) -> Void =
            Lower::Rt("ts_canvas_line_to", &[At(0), At(1), At(2), At(3)]);
        fn quadTo((Null<SkiaValue>), (Null<SkiaValue>), Num, Num, Num, Num) -> Void =
            Lower::Rt("ts_canvas_quad_to", &[At(0), At(1), At(2), At(3), At(4), At(5)]);
        fn cubicTo((Null<SkiaValue>), (Null<SkiaValue>), Num, Num, Num, Num, Num, Num) -> Void =
            Lower::Rt("ts_canvas_cubic_to",
                &[At(0), At(1), At(2), At(3), At(4), At(5), At(6), At(7)]);
        fn arcTo((Null<SkiaValue>), (Null<SkiaValue>), Num, Num, Num, Num, Num) -> Void =
            Lower::Rt("ts_canvas_arc_to", &[At(0), At(1), At(2), At(3), At(4), At(5), At(6)]);
        fn arc((Null<SkiaValue>), (Null<SkiaValue>), Num, Num, Num, Num, Num, Bool) -> Void =
            Lower::Rt("ts_canvas_arc", &[At(0), At(1), At(2), At(3), At(4), At(5), At(6), At(7)]);
        fn ellipse((Null<SkiaValue>), (Null<SkiaValue>), Num, Num, Num, Num, Num, Num, Num, Bool) -> Void =
            Lower::Rt("ts_canvas_ellipse",
                &[At(0), At(1), At(2), At(3), At(4), At(5), At(6), At(7), At(8), At(9)]);
        fn pathRect((Null<SkiaValue>), (Null<SkiaValue>), Num, Num, Num, Num) -> Void =
            Lower::Rt("ts_canvas_path_rect", &[At(0), At(1), At(2), At(3), At(4), At(5)]);
        fn pathRoundRect((Null<SkiaValue>), (Null<SkiaValue>), Num, Num, Num, Num, Num) -> Void =
            Lower::Rt("ts_canvas_path_round_rect",
                &[At(0), At(1), At(2), At(3), At(4), At(5), At(6)]);
        fn closePath((Null<SkiaValue>), (Null<SkiaValue>)) -> Void =
            Lower::Rt("ts_canvas_close_path", &[At(0), At(1)]);
        fn addPath((Null<SkiaValue>), (Null<SkiaValue>), (Null<SkiaValue>)) -> Void =
            Lower::Rt("ts_canvas_add_path", &[At(0), At(1), At(2)]);
        fn fillPath((Null<SkiaValue>), (Null<SkiaValue>), Bool) -> Void =
            Lower::Rt("ts_canvas_fill_path", &[At(0), At(1), At(2)]);
        fn strokePath((Null<SkiaValue>), (Null<SkiaValue>)) -> Void =
            Lower::Rt("ts_canvas_stroke_path", &[At(0), At(1)]);
        fn clipPath((Null<SkiaValue>), (Null<SkiaValue>), Bool) -> Void =
            Lower::Rt("ts_canvas_clip_path", &[At(0), At(1), At(2)]);
        fn pointInPath((Null<SkiaValue>), (Null<SkiaValue>), Num, Num, Bool) -> Num =
            Lower::Rt("ts_canvas_point_in_path", &[At(0), At(1), At(2), At(3), At(4)]);
        fn pointInStroke((Null<SkiaValue>), (Null<SkiaValue>), Num, Num) -> Num =
            Lower::Rt("ts_canvas_point_in_stroke", &[At(0), At(1), At(2), At(3)]);
        fn setLineStyle(SkiaValue, Num, Num, Num) -> Void =
            Lower::Rt("ts_canvas_set_line_style", &[At(0), At(1), At(2), At(3)]);
        fn setAlpha(SkiaValue, Num) -> Void = Lower::Rt("ts_canvas_set_alpha", &[At(0), At(1)]);
        fn setTextAlign(SkiaValue, Num, Num) -> Void =
            Lower::Rt("ts_canvas_set_text_align", &[At(0), At(1), At(2)]);
        fn strokeText(SkiaValue, Str, Num, Num) -> Void =
            Lower::Rt("ts_canvas_stroke_text", &[At(0), At(1), At(2), At(3)]);
        fn textMetrics(SkiaValue, Str, (Prim<F64>)) -> Void =
            Lower::Rt("ts_canvas_text_metrics", &[At(0), At(1), At(2)]);
    }
}
