use super::{Flag, Rt, rt};

/// The helpers `runtime/canvas.c` exports, which forward to the Skia shim.
///
/// Every one takes or answers a `ptr`, which is a `TsSkiaValue`: one counted
/// handle for the context and for a canvas over a texture, the kind being a
/// field of the struct rather than a type here.
pub(super) static MEMBERS: &[Rt] = &[
    rt("ts_canvas_context", "ptr", &["ptr"], Flag::NONE),
    rt("ts_canvas_families", "double", &["ptr"], Flag::NONE),
    rt("ts_canvas_surface", "ptr", &["ptr", "ptr", "double", "double"], Flag::LOOP),
    rt("ts_canvas_set_fill", "void", &["ptr", "double"], Flag::LOOP),
    rt("ts_canvas_set_stroke", "void", &["ptr", "double", "double"], Flag::LOOP),
    rt("ts_canvas_set_font", "void", &["ptr", "ptr", "double"], Flag::LOOP),
    rt("ts_canvas_clear", "void", &["ptr", "double"], Flag::LOOP),
    rt("ts_canvas_fill_rect", "void", &["ptr", "double", "double", "double", "double"], Flag::LOOP),
    rt("ts_canvas_stroke_rect", "void", &["ptr", "double", "double", "double", "double"], Flag::LOOP),
    rt("ts_canvas_fill_circle", "void", &["ptr", "double", "double", "double"], Flag::LOOP),
    rt("ts_canvas_fill_round_rect", "void",
        &["ptr", "double", "double", "double", "double", "double"], Flag::LOOP),
    rt("ts_canvas_fill_text", "void", &["ptr", "ptr", "double", "double"], Flag::LOOP),
    rt("ts_canvas_measure_text", "double", &["ptr", "ptr"], Flag::LOOP),
    rt("ts_canvas_save", "void", &["ptr"], Flag::LOOP),
    rt("ts_canvas_restore", "void", &["ptr"], Flag::LOOP),
    rt("ts_canvas_translate", "void", &["ptr", "double", "double"], Flag::LOOP),
    rt("ts_canvas_rotate", "void", &["ptr", "double"], Flag::LOOP),
    rt("ts_canvas_scale", "void", &["ptr", "double", "double"], Flag::LOOP),
    rt("ts_canvas_flush", "void", &["ptr"], Flag::LOOP),
    rt("ts_skia_dup", "void", &["ptr"], Flag::NONE),
    rt("ts_skia_drop", "void", &["ptr"], Flag::NONE),
];
