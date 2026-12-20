// `ferrits:raylib/text`, one wrapper per raylib entry point in it.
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

int64_t ts_gfx_load_font(const char *fileName) {
    Font r = LoadFont(fileName);
    if (r.glyphCount == 0) tsi_gfx_fail("LoadFont");
    return tsi_gfx_box(&r, sizeof r);
}

int64_t ts_gfx_load_font_ex(const char *fileName, int64_t fontSize, int32_t *codepoints, size_t codepoints_len, int64_t codepointCount) {
    (void)codepoints_len;
    Font r = LoadFontEx(fileName, (int)(fontSize), (int *)(void *)codepoints, (int)(codepointCount));
    if (r.glyphCount == 0) tsi_gfx_fail("LoadFontEx");
    return tsi_gfx_box(&r, sizeof r);
}

int64_t ts_gfx_load_font_from_image(int64_t image, int64_t key, int64_t firstChar) {
    Font r = LoadFontFromImage(*(Image *)(intptr_t)image, tsi_gfx_color(key), (int)(firstChar));
    if (r.glyphCount == 0) tsi_gfx_fail("LoadFontFromImage");
    return tsi_gfx_box(&r, sizeof r);
}

int64_t ts_gfx_load_font_from_memory(const char *fileType, uint8_t *fileData, size_t fileData_len, int64_t dataSize, int64_t fontSize, int32_t *codepoints, size_t codepoints_len, int64_t codepointCount) {
    (void)fileData_len;
    (void)codepoints_len;
    Font r = LoadFontFromMemory(fileType, (unsigned char *)(void *)fileData, (int)(dataSize), (int)(fontSize), (int *)(void *)codepoints, (int)(codepointCount));
    if (r.glyphCount == 0) tsi_gfx_fail("LoadFontFromMemory");
    return tsi_gfx_box(&r, sizeof r);
}

bool ts_gfx_is_font_valid(int64_t font) {
    return IsFontValid(*(Font *)(intptr_t)font);
}

void ts_gfx_unload_font(int64_t font) {
    UnloadFont(*(Font *)(intptr_t)font);
    tsi_gfx_unbox(font);
}

bool ts_gfx_export_font_as_code(int64_t font, const char *fileName) {
    return ExportFontAsCode(*(Font *)(intptr_t)font, fileName);
}

void ts_gfx_draw_fps(int64_t posX, int64_t posY) {
    DrawFPS((int)(posX), (int)(posY));
}

void ts_gfx_draw_text(const char *text, int64_t posX, int64_t posY, int64_t fontSize, int64_t color) {
    DrawText(text, (int)(posX), (int)(posY), (int)(fontSize), tsi_gfx_color(color));
}

void ts_gfx_draw_text_ex(int64_t font, const char *text, double position_x, double position_y, double fontSize, double spacing, int64_t tint) {
    Vector2 position_v;
    position_v.x = (float)position_x;
    position_v.y = (float)position_y;
    DrawTextEx(*(Font *)(intptr_t)font, text, position_v, (float)fontSize, (float)spacing, tsi_gfx_color(tint));
}

void ts_gfx_draw_text_pro(int64_t font, const char *text, double position_x, double position_y, double origin_x, double origin_y, double rotation, double fontSize, double spacing, int64_t tint) {
    Vector2 position_v;
    position_v.x = (float)position_x;
    position_v.y = (float)position_y;
    Vector2 origin_v;
    origin_v.x = (float)origin_x;
    origin_v.y = (float)origin_y;
    DrawTextPro(*(Font *)(intptr_t)font, text, position_v, origin_v, (float)rotation, (float)fontSize, (float)spacing, tsi_gfx_color(tint));
}

void ts_gfx_draw_text_codepoint(int64_t font, int64_t codepoint, double position_x, double position_y, double fontSize, int64_t tint) {
    Vector2 position_v;
    position_v.x = (float)position_x;
    position_v.y = (float)position_y;
    DrawTextCodepoint(*(Font *)(intptr_t)font, (int)(codepoint), position_v, (float)fontSize, tsi_gfx_color(tint));
}

void ts_gfx_draw_text_codepoints(int64_t font, int32_t *codepoints, size_t codepoints_len, int64_t codepointCount, double position_x, double position_y, double fontSize, double spacing, int64_t tint) {
    (void)codepoints_len;
    Vector2 position_v;
    position_v.x = (float)position_x;
    position_v.y = (float)position_y;
    DrawTextCodepoints(*(Font *)(intptr_t)font, (int *)(void *)codepoints, (int)(codepointCount), position_v, (float)fontSize, (float)spacing, tsi_gfx_color(tint));
}

void ts_gfx_set_text_line_spacing(int64_t spacing) {
    SetTextLineSpacing((int)(spacing));
}

int64_t ts_gfx_measure_text(const char *text, int64_t fontSize) {
    return (int64_t)(MeasureText(text, (int)(fontSize)));
}

void ts_gfx_measure_text_ex(int64_t font, const char *text, double fontSize, double spacing, double *out, size_t out_len) {
    Vector2 r = MeasureTextEx(*(Font *)(intptr_t)font, text, (float)fontSize, (float)spacing);
    tsi_gfx_write_vector2(out, out_len, r);
}

void ts_gfx_measure_text_codepoints(int64_t font, int32_t *codepoints, size_t codepoints_len, int64_t length, double fontSize, double spacing, double *out, size_t out_len) {
    (void)codepoints_len;
    Vector2 r = MeasureTextCodepoints(*(Font *)(intptr_t)font, (int *)(void *)codepoints, (int)(length), (float)fontSize, (float)spacing);
    tsi_gfx_write_vector2(out, out_len, r);
}

int64_t ts_gfx_get_glyph_index(int64_t font, int64_t codepoint) {
    return (int64_t)(GetGlyphIndex(*(Font *)(intptr_t)font, (int)(codepoint)));
}

int64_t ts_gfx_get_glyph_info(int64_t font, int64_t codepoint) {
    GlyphInfo r = GetGlyphInfo(*(Font *)(intptr_t)font, (int)(codepoint));
    return tsi_gfx_box(&r, sizeof r);
}

void ts_gfx_get_glyph_atlas_rec(int64_t font, int64_t codepoint, double *out, size_t out_len) {
    Rectangle r = GetGlyphAtlasRec(*(Font *)(intptr_t)font, (int)(codepoint));
    tsi_gfx_write_rectangle(out, out_len, r);
}

ferrits_str ts_gfx_load_utf8(int32_t *codepoints, size_t codepoints_len, int64_t length) {
    (void)codepoints_len;
    return tsi_gfx_str_owned(LoadUTF8((int *)(void *)codepoints, (int)(length)));
}

int64_t ts_gfx_get_codepoint_count(const char *text) {
    return (int64_t)(GetCodepointCount(text));
}

int64_t ts_gfx_get_codepoint(const char *text, int32_t *codepointSize, size_t codepointSize_len) {
    (void)codepointSize_len;
    return (int64_t)(GetCodepoint(text, (int *)(void *)codepointSize));
}

int64_t ts_gfx_get_codepoint_next(const char *text, int32_t *codepointSize, size_t codepointSize_len) {
    (void)codepointSize_len;
    return (int64_t)(GetCodepointNext(text, (int *)(void *)codepointSize));
}

int64_t ts_gfx_get_codepoint_previous(const char *text, int32_t *codepointSize, size_t codepointSize_len) {
    (void)codepointSize_len;
    return (int64_t)(GetCodepointPrevious(text, (int *)(void *)codepointSize));
}

ferrits_str ts_gfx_codepoint_to_utf8(int64_t codepoint, int32_t *utf8Size, size_t utf8Size_len) {
    (void)utf8Size_len;
    return tsi_gfx_str(CodepointToUTF8((int)(codepoint), (int *)(void *)utf8Size));
}

int64_t ts_gfx_text_copy(uint8_t *dst, size_t dst_len, const char *src) {
    (void)dst_len;
    return (int64_t)(TextCopy((char *)dst, src));
}

bool ts_gfx_text_is_equal(const char *text1, const char *text2) {
    return TextIsEqual(text1, text2);
}

int64_t ts_gfx_text_length(const char *text) {
    return (int64_t)(TextLength(text));
}

ferrits_str ts_gfx_text_subtext(const char *text, int64_t position, int64_t length) {
    return tsi_gfx_str(TextSubtext(text, (int)(position), (int)(length)));
}

ferrits_str ts_gfx_text_remove_spaces(const char *text) {
    return tsi_gfx_str(TextRemoveSpaces(text));
}

ferrits_str ts_gfx_get_text_between(const char *text, const char *begin, const char *end) {
    return tsi_gfx_str(GetTextBetween(text, begin, end));
}

ferrits_str ts_gfx_text_replace(const char *text, const char *search, const char *replacement) {
    return tsi_gfx_str(TextReplace(text, search, replacement));
}

ferrits_str ts_gfx_text_replace_alloc(const char *text, const char *search, const char *replacement) {
    return tsi_gfx_str_owned(TextReplaceAlloc(text, search, replacement));
}

ferrits_str ts_gfx_text_replace_between(const char *text, const char *begin, const char *end, const char *replacement) {
    return tsi_gfx_str(TextReplaceBetween(text, begin, end, replacement));
}

ferrits_str ts_gfx_text_replace_between_alloc(const char *text, const char *begin, const char *end, const char *replacement) {
    return tsi_gfx_str_owned(TextReplaceBetweenAlloc(text, begin, end, replacement));
}

ferrits_str ts_gfx_text_insert(const char *text, const char *insert, int64_t position) {
    return tsi_gfx_str(TextInsert(text, insert, (int)(position)));
}

ferrits_str ts_gfx_text_insert_alloc(const char *text, const char *insert, int64_t position) {
    return tsi_gfx_str_owned(TextInsertAlloc(text, insert, (int)(position)));
}

void ts_gfx_text_append(uint8_t *text, size_t text_len, const char *append, int32_t *position, size_t position_len) {
    (void)text_len;
    (void)position_len;
    TextAppend((char *)text, append, (int *)(void *)position);
}

int64_t ts_gfx_text_find_index(const char *text, const char *search) {
    return (int64_t)(TextFindIndex(text, search));
}

ferrits_str ts_gfx_text_to_upper(const char *text) {
    return tsi_gfx_str(TextToUpper(text));
}

ferrits_str ts_gfx_text_to_lower(const char *text) {
    return tsi_gfx_str(TextToLower(text));
}

ferrits_str ts_gfx_text_to_pascal(const char *text) {
    return tsi_gfx_str(TextToPascal(text));
}

ferrits_str ts_gfx_text_to_snake(const char *text) {
    return tsi_gfx_str(TextToSnake(text));
}

ferrits_str ts_gfx_text_to_camel(const char *text) {
    return tsi_gfx_str(TextToCamel(text));
}

int64_t ts_gfx_text_to_integer(const char *text) {
    return (int64_t)(TextToInteger(text));
}

double ts_gfx_text_to_float(const char *text) {
    return (double)(TextToFloat(text));
}

// The fields of the structs raylib keeps behind a handle. A pointer one
// answers is borrowed: it points into what the outer handle owns.

int64_t ts_gfx_get_font_base_size(int64_t h) {
    return (int64_t)(((Font *)(intptr_t)h)->baseSize);
}

void ts_gfx_set_font_base_size(int64_t h, int64_t v) {
    ((Font *)(intptr_t)h)->baseSize = (int)v;
}

int64_t ts_gfx_get_font_glyph_count(int64_t h) {
    return (int64_t)(((Font *)(intptr_t)h)->glyphCount);
}

void ts_gfx_set_font_glyph_count(int64_t h, int64_t v) {
    ((Font *)(intptr_t)h)->glyphCount = (int)v;
}

int64_t ts_gfx_get_font_glyph_padding(int64_t h) {
    return (int64_t)(((Font *)(intptr_t)h)->glyphPadding);
}

void ts_gfx_set_font_glyph_padding(int64_t h, int64_t v) {
    ((Font *)(intptr_t)h)->glyphPadding = (int)v;
}

void ts_gfx_set_font_texture(int64_t h, const double *v, size_t v_len) {
    ((Font *)(intptr_t)h)->texture = tsi_gfx_read_texture(v, v_len);
}

void ts_gfx_get_font_texture(int64_t h, double *out, size_t out_len) {
    tsi_gfx_write_texture(out, out_len, ((Font *)(intptr_t)h)->texture);
}

void ts_gfx_get_font_recs_at(int64_t h, int64_t i, double *out, size_t out_len) {
    tsi_gfx_write_rectangle(out, out_len, ((Font *)(intptr_t)h)->recs[i]);
}

int64_t ts_gfx_get_font_glyphs_at(int64_t h, int64_t i) {
    return (int64_t)(intptr_t)&((Font *)(intptr_t)h)->glyphs[i];
}

int64_t ts_gfx_get_glyph_info_value(int64_t h) {
    return (int64_t)(((GlyphInfo *)(intptr_t)h)->value);
}

void ts_gfx_set_glyph_info_value(int64_t h, int64_t v) {
    ((GlyphInfo *)(intptr_t)h)->value = (int)v;
}

int64_t ts_gfx_get_glyph_info_offset_x(int64_t h) {
    return (int64_t)(((GlyphInfo *)(intptr_t)h)->offsetX);
}

void ts_gfx_set_glyph_info_offset_x(int64_t h, int64_t v) {
    ((GlyphInfo *)(intptr_t)h)->offsetX = (int)v;
}

int64_t ts_gfx_get_glyph_info_offset_y(int64_t h) {
    return (int64_t)(((GlyphInfo *)(intptr_t)h)->offsetY);
}

void ts_gfx_set_glyph_info_offset_y(int64_t h, int64_t v) {
    ((GlyphInfo *)(intptr_t)h)->offsetY = (int)v;
}

int64_t ts_gfx_get_glyph_info_advance_x(int64_t h) {
    return (int64_t)(((GlyphInfo *)(intptr_t)h)->advanceX);
}

void ts_gfx_set_glyph_info_advance_x(int64_t h, int64_t v) {
    ((GlyphInfo *)(intptr_t)h)->advanceX = (int)v;
}

int64_t ts_gfx_get_glyph_info_image(int64_t h) {
    return (int64_t)(intptr_t)&((GlyphInfo *)(intptr_t)h)->image;
}
