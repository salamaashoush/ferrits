// `tsllvm:gfx/text`, one wrapper per raylib entry point in it.
//
// Written by `runtime/vendor/raylib/genshim.py` from `raylib.h`, which is
// the only place to change any of it: the same parse writes the member
// table, the runtime table and the TypeScript over them, so the four cannot
// disagree about arity. `runtime/gfx.c` beside this is the hand-written
// half, and `runtime/gfx.h` carries what they share.
//
// The marshalling is described at the top of the generator. In short: a
// value struct arrives flattened or through a `Float64Array` window and
// leaves through one, a `Color` is one `i64` as 0xRRGGBBAA, and anything
// holding a pointer of its own is malloc'd once and travels as an `i64`.
#include "gfx.h"

int64_t ts_gfx_get_font_default(void) {
    Font r = GetFontDefault();
    return tsi_gfx_box(&r, sizeof r);
}

int64_t ts_gfx_load_font(TsString *fileName) {
    Font r = LoadFont(tsi_cstr(fileName));
    if (r.glyphCount == 0) tsi_gfx_fail("LoadFont");
    return tsi_gfx_box(&r, sizeof r);
}

int64_t ts_gfx_load_font_ex(TsString *fileName, int64_t fontSize, TsArray *codepoints, int64_t codepointCount) {
    Font r = LoadFontEx(tsi_cstr(fileName), (int)(fontSize), (int *)tsi_gfx_data(codepoints), (int)(codepointCount));
    if (r.glyphCount == 0) tsi_gfx_fail("LoadFontEx");
    return tsi_gfx_box(&r, sizeof r);
}

int64_t ts_gfx_load_font_from_image(int64_t image, int64_t key, int64_t firstChar) {
    Font r = LoadFontFromImage(*(Image *)(intptr_t)image, tsi_gfx_color(key), (int)(firstChar));
    if (r.glyphCount == 0) tsi_gfx_fail("LoadFontFromImage");
    return tsi_gfx_box(&r, sizeof r);
}

int64_t ts_gfx_load_font_from_memory(TsString *fileType, TsArray *fileData, int64_t dataSize, int64_t fontSize, TsArray *codepoints, int64_t codepointCount) {
    Font r = LoadFontFromMemory(tsi_cstr(fileType), (unsigned char *)tsi_gfx_data(fileData), (int)(dataSize), (int)(fontSize), (int *)tsi_gfx_data(codepoints), (int)(codepointCount));
    if (r.glyphCount == 0) tsi_gfx_fail("LoadFontFromMemory");
    return tsi_gfx_box(&r, sizeof r);
}

int32_t ts_gfx_is_font_valid(int64_t font) {
    return IsFontValid(*(Font *)(intptr_t)font) ? 1 : 0;
}

void ts_gfx_unload_font(int64_t font) {
    UnloadFont(*(Font *)(intptr_t)font);
    tsi_gfx_unbox(font);
}

int32_t ts_gfx_export_font_as_code(int64_t font, TsString *fileName) {
    return ExportFontAsCode(*(Font *)(intptr_t)font, tsi_cstr(fileName)) ? 1 : 0;
}

void ts_gfx_draw_fps(int64_t posX, int64_t posY) {
    DrawFPS((int)(posX), (int)(posY));
}

void ts_gfx_draw_text(TsString *text, int64_t posX, int64_t posY, int64_t fontSize, int64_t color) {
    DrawText(tsi_cstr(text), (int)(posX), (int)(posY), (int)(fontSize), tsi_gfx_color(color));
}

void ts_gfx_draw_text_ex(int64_t font, TsString *text, double position_x, double position_y, double fontSize, double spacing, int64_t tint) {
    Vector2 position_v;
    position_v.x = (float)position_x;
    position_v.y = (float)position_y;
    DrawTextEx(*(Font *)(intptr_t)font, tsi_cstr(text), position_v, (float)fontSize, (float)spacing, tsi_gfx_color(tint));
}

void ts_gfx_draw_text_pro(int64_t font, TsString *text, double position_x, double position_y, double origin_x, double origin_y, double rotation, double fontSize, double spacing, int64_t tint) {
    Vector2 position_v;
    position_v.x = (float)position_x;
    position_v.y = (float)position_y;
    Vector2 origin_v;
    origin_v.x = (float)origin_x;
    origin_v.y = (float)origin_y;
    DrawTextPro(*(Font *)(intptr_t)font, tsi_cstr(text), position_v, origin_v, (float)rotation, (float)fontSize, (float)spacing, tsi_gfx_color(tint));
}

void ts_gfx_draw_text_codepoint(int64_t font, int64_t codepoint, double position_x, double position_y, double fontSize, int64_t tint) {
    Vector2 position_v;
    position_v.x = (float)position_x;
    position_v.y = (float)position_y;
    DrawTextCodepoint(*(Font *)(intptr_t)font, (int)(codepoint), position_v, (float)fontSize, tsi_gfx_color(tint));
}

void ts_gfx_draw_text_codepoints(int64_t font, TsArray *codepoints, int64_t codepointCount, double position_x, double position_y, double fontSize, double spacing, int64_t tint) {
    Vector2 position_v;
    position_v.x = (float)position_x;
    position_v.y = (float)position_y;
    DrawTextCodepoints(*(Font *)(intptr_t)font, (int *)tsi_gfx_data(codepoints), (int)(codepointCount), position_v, (float)fontSize, (float)spacing, tsi_gfx_color(tint));
}

void ts_gfx_set_text_line_spacing(int64_t spacing) {
    SetTextLineSpacing((int)(spacing));
}

int64_t ts_gfx_measure_text(TsString *text, int64_t fontSize) {
    return (int64_t)(MeasureText(tsi_cstr(text), (int)(fontSize)));
}

void ts_gfx_measure_text_ex(int64_t font, TsString *text, double fontSize, double spacing, TsArray *out) {
    Vector2 r = MeasureTextEx(*(Font *)(intptr_t)font, tsi_cstr(text), (float)fontSize, (float)spacing);
    tsi_gfx_write_vector2(out, r);
}

void ts_gfx_measure_text_codepoints(int64_t font, TsArray *codepoints, int64_t length, double fontSize, double spacing, TsArray *out) {
    Vector2 r = MeasureTextCodepoints(*(Font *)(intptr_t)font, (int *)tsi_gfx_data(codepoints), (int)(length), (float)fontSize, (float)spacing);
    tsi_gfx_write_vector2(out, r);
}

int64_t ts_gfx_get_glyph_index(int64_t font, int64_t codepoint) {
    return (int64_t)(GetGlyphIndex(*(Font *)(intptr_t)font, (int)(codepoint)));
}

int64_t ts_gfx_get_glyph_info(int64_t font, int64_t codepoint) {
    GlyphInfo r = GetGlyphInfo(*(Font *)(intptr_t)font, (int)(codepoint));
    return tsi_gfx_box(&r, sizeof r);
}

void ts_gfx_get_glyph_atlas_rec(int64_t font, int64_t codepoint, TsArray *out) {
    Rectangle r = GetGlyphAtlasRec(*(Font *)(intptr_t)font, (int)(codepoint));
    tsi_gfx_write_rectangle(out, r);
}

TsString *ts_gfx_load_utf8(TsArray *codepoints, int64_t length) {
    return tsi_gfx_str_owned(LoadUTF8((int *)tsi_gfx_data(codepoints), (int)(length)));
}

int64_t ts_gfx_get_codepoint_count(TsString *text) {
    return (int64_t)(GetCodepointCount(tsi_cstr(text)));
}

int64_t ts_gfx_get_codepoint(TsString *text, TsArray *codepointSize) {
    return (int64_t)(GetCodepoint(tsi_cstr(text), (int *)tsi_gfx_data(codepointSize)));
}

int64_t ts_gfx_get_codepoint_next(TsString *text, TsArray *codepointSize) {
    return (int64_t)(GetCodepointNext(tsi_cstr(text), (int *)tsi_gfx_data(codepointSize)));
}

int64_t ts_gfx_get_codepoint_previous(TsString *text, TsArray *codepointSize) {
    return (int64_t)(GetCodepointPrevious(tsi_cstr(text), (int *)tsi_gfx_data(codepointSize)));
}

TsString *ts_gfx_codepoint_to_utf8(int64_t codepoint, TsArray *utf8Size) {
    return tsi_gfx_str(CodepointToUTF8((int)(codepoint), (int *)tsi_gfx_data(utf8Size)));
}

int64_t ts_gfx_text_copy(TsArray *dst, TsString *src) {
    return (int64_t)(TextCopy((char *)tsi_gfx_data(dst), tsi_cstr(src)));
}

int32_t ts_gfx_text_is_equal(TsString *text1, TsString *text2) {
    return TextIsEqual(tsi_cstr(text1), tsi_cstr(text2)) ? 1 : 0;
}

int64_t ts_gfx_text_length(TsString *text) {
    return (int64_t)(TextLength(tsi_cstr(text)));
}

TsString *ts_gfx_text_subtext(TsString *text, int64_t position, int64_t length) {
    return tsi_gfx_str(TextSubtext(tsi_cstr(text), (int)(position), (int)(length)));
}

TsString *ts_gfx_text_remove_spaces(TsString *text) {
    return tsi_gfx_str(TextRemoveSpaces(tsi_cstr(text)));
}

TsString *ts_gfx_get_text_between(TsString *text, TsString *begin, TsString *end) {
    return tsi_gfx_str(GetTextBetween(tsi_cstr(text), tsi_cstr(begin), tsi_cstr(end)));
}

TsString *ts_gfx_text_replace(TsString *text, TsString *search, TsString *replacement) {
    return tsi_gfx_str(TextReplace(tsi_cstr(text), tsi_cstr(search), tsi_cstr(replacement)));
}

TsString *ts_gfx_text_replace_alloc(TsString *text, TsString *search, TsString *replacement) {
    return tsi_gfx_str_owned(TextReplaceAlloc(tsi_cstr(text), tsi_cstr(search), tsi_cstr(replacement)));
}

TsString *ts_gfx_text_replace_between(TsString *text, TsString *begin, TsString *end, TsString *replacement) {
    return tsi_gfx_str(TextReplaceBetween(tsi_cstr(text), tsi_cstr(begin), tsi_cstr(end), tsi_cstr(replacement)));
}

TsString *ts_gfx_text_replace_between_alloc(TsString *text, TsString *begin, TsString *end, TsString *replacement) {
    return tsi_gfx_str_owned(TextReplaceBetweenAlloc(tsi_cstr(text), tsi_cstr(begin), tsi_cstr(end), tsi_cstr(replacement)));
}

TsString *ts_gfx_text_insert(TsString *text, TsString *insert, int64_t position) {
    return tsi_gfx_str(TextInsert(tsi_cstr(text), tsi_cstr(insert), (int)(position)));
}

TsString *ts_gfx_text_insert_alloc(TsString *text, TsString *insert, int64_t position) {
    return tsi_gfx_str_owned(TextInsertAlloc(tsi_cstr(text), tsi_cstr(insert), (int)(position)));
}

void ts_gfx_text_append(TsArray *text, TsString *append, TsArray *position) {
    TextAppend((char *)tsi_gfx_data(text), tsi_cstr(append), (int *)tsi_gfx_data(position));
}

int64_t ts_gfx_text_find_index(TsString *text, TsString *search) {
    return (int64_t)(TextFindIndex(tsi_cstr(text), tsi_cstr(search)));
}

TsString *ts_gfx_text_to_upper(TsString *text) {
    return tsi_gfx_str(TextToUpper(tsi_cstr(text)));
}

TsString *ts_gfx_text_to_lower(TsString *text) {
    return tsi_gfx_str(TextToLower(tsi_cstr(text)));
}

TsString *ts_gfx_text_to_pascal(TsString *text) {
    return tsi_gfx_str(TextToPascal(tsi_cstr(text)));
}

TsString *ts_gfx_text_to_snake(TsString *text) {
    return tsi_gfx_str(TextToSnake(tsi_cstr(text)));
}

TsString *ts_gfx_text_to_camel(TsString *text) {
    return tsi_gfx_str(TextToCamel(tsi_cstr(text)));
}

int64_t ts_gfx_text_to_integer(TsString *text) {
    return (int64_t)(TextToInteger(tsi_cstr(text)));
}

double ts_gfx_text_to_float(TsString *text) {
    return (double)(TextToFloat(tsi_cstr(text)));
}

// The fields of the structs raylib keeps behind a handle. A pointer one
// answers is borrowed: it points into what the outer handle owns.

int64_t ts_gfx_get_font_base_size(int64_t h) {
    return (int64_t)(((Font *)(intptr_t)h)->baseSize);
}

void ts_gfx_set_font_base_size(int64_t h, int64_t v) {
    ((Font *)(intptr_t)h)->baseSize = (int)(v);
}

int64_t ts_gfx_get_font_glyph_count(int64_t h) {
    return (int64_t)(((Font *)(intptr_t)h)->glyphCount);
}

void ts_gfx_set_font_glyph_count(int64_t h, int64_t v) {
    ((Font *)(intptr_t)h)->glyphCount = (int)(v);
}

int64_t ts_gfx_get_font_glyph_padding(int64_t h) {
    return (int64_t)(((Font *)(intptr_t)h)->glyphPadding);
}

void ts_gfx_set_font_glyph_padding(int64_t h, int64_t v) {
    ((Font *)(intptr_t)h)->glyphPadding = (int)(v);
}

void ts_gfx_set_font_texture(int64_t h, TsArray *v) {
    ((Font *)(intptr_t)h)->texture = tsi_gfx_read_texture(v);
}

void ts_gfx_get_font_texture(int64_t h, TsArray *out) {
    tsi_gfx_write_texture(out, ((Font *)(intptr_t)h)->texture);
}

void ts_gfx_get_font_recs_at(int64_t h, int64_t i, TsArray *out) {
    tsi_gfx_write_rectangle(out, ((Font *)(intptr_t)h)->recs[i]);
}

int64_t ts_gfx_get_font_glyphs_at(int64_t h, int64_t i) {
    return (int64_t)(intptr_t)&((Font *)(intptr_t)h)->glyphs[i];
}

int64_t ts_gfx_get_glyph_info_value(int64_t h) {
    return (int64_t)(((GlyphInfo *)(intptr_t)h)->value);
}

void ts_gfx_set_glyph_info_value(int64_t h, int64_t v) {
    ((GlyphInfo *)(intptr_t)h)->value = (int)(v);
}

int64_t ts_gfx_get_glyph_info_offset_x(int64_t h) {
    return (int64_t)(((GlyphInfo *)(intptr_t)h)->offsetX);
}

void ts_gfx_set_glyph_info_offset_x(int64_t h, int64_t v) {
    ((GlyphInfo *)(intptr_t)h)->offsetX = (int)(v);
}

int64_t ts_gfx_get_glyph_info_offset_y(int64_t h) {
    return (int64_t)(((GlyphInfo *)(intptr_t)h)->offsetY);
}

void ts_gfx_set_glyph_info_offset_y(int64_t h, int64_t v) {
    ((GlyphInfo *)(intptr_t)h)->offsetY = (int)(v);
}

int64_t ts_gfx_get_glyph_info_advance_x(int64_t h) {
    return (int64_t)(((GlyphInfo *)(intptr_t)h)->advanceX);
}

void ts_gfx_set_glyph_info_advance_x(int64_t h, int64_t v) {
    ((GlyphInfo *)(intptr_t)h)->advanceX = (int)(v);
}

int64_t ts_gfx_get_glyph_info_image(int64_t h) {
    return (int64_t)(intptr_t)&((GlyphInfo *)(intptr_t)h)->image;
}
