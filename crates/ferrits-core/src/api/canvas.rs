use super::*;

members! {
    // The raw half of Canvas 2D: what `lib/@ferrits/canvas/` calls, one line
    // per helper `runtime/canvas.c` exports. The surface a program sees is
    // the standard's `CanvasRenderingContext2D`, which is TypeScript over
    // these, the way `ferrits:webgpu` is TypeScript over `ferrits:webgpu/raw`.
    //
    // A colour crosses as one number rather than four, because that is what
    // Skia's `SkColor` is and what the 2D context parses its strings into.
    "ferrits:canvas/raw" {
        fn families(SkiaValue) -> Num = Lower::Rt("ts_canvas_families", &[At(0)]);
        fn surface(SkiaValue, GPUValue, Num, Num) -> SkiaValue =
            Lower::Rt("ts_canvas_surface", &[At(0), At(1), At(2), At(3)]);
        fn setFill(SkiaValue, Num) -> Void = Lower::Rt("ts_canvas_set_fill", &[At(0), At(1)]);
        fn setStroke(SkiaValue, Num, Num) -> Void =
            Lower::Rt("ts_canvas_set_stroke", &[At(0), At(1), At(2)]);
        fn setFont(SkiaValue, Str, Num, Num, Num, Num) -> Void =
            Lower::Rt("ts_canvas_set_font", &[At(0), At(1), At(2), At(3), At(4), At(5)]);
        fn setTextStyle(SkiaValue, Num, Num, Num, Num, Num, Num) -> Void =
            Lower::Rt("ts_canvas_set_text_style",
                &[At(0), At(1), At(2), At(3), At(4), At(5), At(6)]);
        fn setLang(SkiaValue, Str) -> Void = Lower::Rt("ts_canvas_set_lang", &[At(0), At(1)]);
        fn clear(SkiaValue, Num) -> Void = Lower::Rt("ts_canvas_clear", &[At(0), At(1)]);
        fn fillRect(SkiaValue, Num, Num, Num, Num) -> Void =
            Lower::Rt("ts_canvas_fill_rect", &[At(0), At(1), At(2), At(3), At(4)]);
        fn strokeRect(SkiaValue, Num, Num, Num, Num) -> Void =
            Lower::Rt("ts_canvas_stroke_rect", &[At(0), At(1), At(2), At(3), At(4)]);
        fn fillCircle(SkiaValue, Num, Num, Num) -> Void =
            Lower::Rt("ts_canvas_fill_circle", &[At(0), At(1), At(2), At(3)]);
        fn fillRoundRect(SkiaValue, Num, Num, Num, Num, Num) -> Void =
            Lower::Rt("ts_canvas_fill_round_rect", &[At(0), At(1), At(2), At(3), At(4), At(5)]);
        fn fillText(SkiaValue, Str, Num, Num, Num) -> Void =
            Lower::Rt("ts_canvas_fill_text", &[At(0), At(1), At(2), At(3), At(4)]);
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
        fn pathRoundRect((Null<SkiaValue>), (Null<SkiaValue>), Num, Num, Num, Num, (Prim<F64>)) -> Void =
            Lower::Rt("ts_canvas_path_round_rect",
                &[At(0), At(1), At(2), At(3), At(4), At(5), At(6)]);
        fn closePath((Null<SkiaValue>), (Null<SkiaValue>)) -> Void =
            Lower::Rt("ts_canvas_close_path", &[At(0), At(1)]);
        fn addPath((Null<SkiaValue>), (Null<SkiaValue>), (Null<SkiaValue>), (Null<(Prim<F64>)>)) -> Void =
            Lower::Rt("ts_canvas_add_path", &[At(0), At(1), At(2), At(3)]);
        fn pathFrom((Null<Str>), (Null<SkiaValue>)) -> SkiaValue =
            Lower::Rt("ts_canvas_path_from", &[At(0), At(1)]);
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
        fn strokeText(SkiaValue, Str, Num, Num, Num) -> Void =
            Lower::Rt("ts_canvas_stroke_text", &[At(0), At(1), At(2), At(3), At(4)]);
        fn textMetrics(SkiaValue, Str, (Prim<F64>)) -> Void =
            Lower::Rt("ts_canvas_text_metrics", &[At(0), At(1), At(2)]);
        // The transform, which the standard names as six numbers in column
        // order and Skia arranges differently. The translation is the shim's.
        fn transform(SkiaValue, Num, Num, Num, Num, Num, Num) -> Void =
            Lower::Rt("ts_canvas_transform",
                &[At(0), At(1), At(2), At(3), At(4), At(5), At(6)]);
        fn setTransform(SkiaValue, Num, Num, Num, Num, Num, Num) -> Void =
            Lower::Rt("ts_canvas_set_transform",
                &[At(0), At(1), At(2), At(3), At(4), At(5), At(6)]);
        fn resetTransform(SkiaValue) -> Void =
            Lower::Rt("ts_canvas_reset_transform", &[At(0)]);
        fn getTransform(SkiaValue, (Prim<F64>)) -> Void =
            Lower::Rt("ts_canvas_get_transform", &[At(0), At(1)]);

        fn setLineDash(SkiaValue, (Null<(Prim<F64>)>), Num) -> Void =
            Lower::Rt("ts_canvas_set_line_dash", &[At(0), At(1), At(2)]);
        fn setComposite(SkiaValue, Num) -> Void =
            Lower::Rt("ts_canvas_set_composite", &[At(0), At(1)]);
        fn setShadow(SkiaValue, Num, Num, Num, Num) -> Void =
            Lower::Rt("ts_canvas_set_shadow", &[At(0), At(1), At(2), At(3), At(4)]);
        fn reset(SkiaValue) -> Void = Lower::Rt("ts_canvas_reset", &[At(0)]);
        fn setFilter(SkiaValue, (Null<(Prim<F64>)>)) -> Void =
            Lower::Rt("ts_canvas_set_filter", &[At(0), At(1)]);
        fn clearRect(SkiaValue, Num, Num, Num, Num) -> Void =
            Lower::Rt("ts_canvas_clear_rect", &[At(0), At(1), At(2), At(3), At(4)]);
        fn setSmoothing(SkiaValue, Num, Num) -> Void =
            Lower::Rt("ts_canvas_set_smoothing", &[At(0), At(1), At(2)]);

        // A gradient and a pattern are both a paint, which is a description
        // rather than a shader: the standard lets a stop be added after the
        // gradient has drawn, so the shader is built when it is used.
        fn gradient(Num, (Prim<F64>)) -> SkiaValue =
            Lower::Rt("ts_canvas_gradient", &[At(0), At(1)]);
        fn addStop(SkiaValue, Num, Num) -> Void =
            Lower::Rt("ts_canvas_add_stop", &[At(0), At(1), At(2)]);
        fn pattern(SkiaValue, Num) -> SkiaValue =
            Lower::Rt("ts_canvas_pattern", &[At(0), At(1)]);
        fn setFillPaint(SkiaValue, (Null<SkiaValue>)) -> Void =
            Lower::Rt("ts_canvas_set_fill_paint", &[At(0), At(1)]);
        fn setStrokePaint(SkiaValue, (Null<SkiaValue>)) -> Void =
            Lower::Rt("ts_canvas_set_stroke_paint", &[At(0), At(1)]);
        fn patternTransform(SkiaValue, (Prim<F64>)) -> Void =
            Lower::Rt("ts_canvas_pattern_transform", &[At(0), At(1)]);

        // Images, and the pixels behind `ImageData`. Reading them back is
        // one call that waits, because the standard's `getImageData` is
        // synchronous and Dawn's mapping is not.
        fn image((Prim<U8>)) -> SkiaValue = Lower::Rt("ts_canvas_image", &[At(0)]);
        fn imagePixels((Prim<U8C>), Num, Num) -> SkiaValue =
            Lower::Rt("ts_canvas_image_pixels", &[At(0), At(1), At(2)]);
        fn imagePixelsCs((Prim<U8C>), Num, Num, Num) -> SkiaValue =
            Lower::Rt("ts_canvas_image_pixels_cs", &[At(0), At(1), At(2), At(3)]);
        fn imagePixelsF16((Prim<F16>), Num, Num, Num) -> SkiaValue =
            Lower::Rt("ts_canvas_image_pixels_f16", &[At(0), At(1), At(2), At(3)]);
        fn imageWidth(SkiaValue) -> Num = Lower::Rt("ts_canvas_image_width", &[At(0)]);
        fn imageHeight(SkiaValue) -> Num = Lower::Rt("ts_canvas_image_height", &[At(0)]);
        fn drawImage(SkiaValue, SkiaValue, Num, Num, Num, Num, Num, Num, Num, Num) -> Void =
            Lower::Rt("ts_canvas_draw_image",
                &[At(0), At(1), At(2), At(3), At(4), At(5), At(6), At(7), At(8), At(9)]);
        fn putPixels(SkiaValue, SkiaValue, Num, Num, Num, Num, Num, Num) -> Void =
            Lower::Rt("ts_canvas_put_pixels",
                &[At(0), At(1), At(2), At(3), At(4), At(5), At(6), At(7)]);
        fn readPixels(SkiaValue, Num, Num, Num, Num, (Prim<U8C>), Num) -> Num =
            Lower::Rt("ts_canvas_read_pixels",
                &[At(0), At(1), At(2), At(3), At(4), At(5), At(6)]);
        fn readPixelsF16(SkiaValue, Num, Num, Num, Num, (Prim<F16>), Num) -> Num =
            Lower::Rt("ts_canvas_read_pixels_f16",
                &[At(0), At(1), At(2), At(3), At(4), At(5), At(6)]);

        // The context every canvas on this thread shares, on a device the
        // runtime made, and the canvases a program makes rather than a
        // window: `OffscreenCanvas` and what it hands out.
        fn sharedContext() -> SkiaValue = Lower::Rt("ts_canvas_shared_context", &[]);
        fn contextDevice(SkiaValue) -> GPUValue = Lower::Rt("ts_canvas_context_device", &[At(0)]);
        fn contextAdapter(SkiaValue) -> GPUValue = Lower::Rt("ts_canvas_context_adapter", &[At(0)]);
        fn offscreen(SkiaValue, Num, Num, Bool, Num) -> SkiaValue =
            Lower::Rt("ts_canvas_offscreen", &[At(0), At(1), At(2), At(3), At(4)]);
        fn retarget(SkiaValue, SkiaValue, GPUValue, Num, Num) -> Void =
            Lower::Rt("ts_canvas_retarget", &[At(0), At(1), At(2), At(3), At(4)]);
        fn resize(SkiaValue, Num, Num) -> Void = Lower::Rt("ts_canvas_resize", &[At(0), At(1), At(2)]);
        fn snapshot(SkiaValue) -> SkiaValue = Lower::Rt("ts_canvas_snapshot", &[At(0)]);
        fn transfer(SkiaValue) -> SkiaValue = Lower::Rt("ts_canvas_transfer", &[At(0)]);
        fn show(SkiaValue, (Null<SkiaValue>)) -> Void = Lower::Rt("ts_canvas_show", &[At(0), At(1)]);
        fn drawCanvas(SkiaValue, SkiaValue, Num, Num, Num, Num, Num, Num, Num, Num) -> Void =
            Lower::Rt("ts_canvas_draw_canvas",
                &[At(0), At(1), At(2), At(3), At(4), At(5), At(6), At(7), At(8), At(9)]);
        fn encode(SkiaValue, Num, Num) -> Bytes = Lower::Rt("ts_canvas_encode", &[At(0), At(1), At(2)]);
        fn encodeImage(SkiaValue, Num, Num) -> Bytes =
            Lower::Rt("ts_canvas_encode_image", &[At(0), At(1), At(2)]);
        // A WebGPU texture as an image, a copy into one, and an image's
        // pixels in a texel layout: where the 2D context and WebGPU meet.
        fn textureImage(GPUValue, Num) -> SkiaValue =
            Lower::Rt("ts_canvas_texture_image", &[At(0), At(1)]);
        fn copyToTexture(SkiaValue, GPUValue, Num, Num, Num, Num, Num, Num, Num, Num, Num) -> Num =
            Lower::Rt("ts_canvas_copy_to_texture",
                &[At(0), At(1), At(2), At(3), At(4), At(5), At(6), At(7), At(8), At(9), At(10)]);
        fn imageRead(SkiaValue, Num, Num, Num, Num, Num, Num, Num, Num) -> Bytes =
            Lower::Rt("ts_canvas_image_read",
                &[At(0), At(1), At(2), At(3), At(4), At(5), At(6), At(7), At(8)]);
        fn imageDerive(SkiaValue, SkiaValue, (Prim<F64>), Num, Num, Num, Num, Num) -> SkiaValue =
            Lower::Rt("ts_canvas_image_derive",
                &[At(0), At(1), At(2), At(3), At(4), At(5), At(6), At(7)]);
    }
}
