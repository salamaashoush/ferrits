// `ferrits:raylib/gui`, one wrapper per raylib entry point in it.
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
#include "raygui.h"

void ts_gfx_gui_enable(void) {
    GuiEnable();
}

void ts_gfx_gui_disable(void) {
    GuiDisable();
}

void ts_gfx_gui_lock(void) {
    GuiLock();
}

void ts_gfx_gui_unlock(void) {
    GuiUnlock();
}

bool ts_gfx_gui_is_locked(void) {
    return GuiIsLocked();
}

void ts_gfx_gui_set_alpha(double alpha) {
    GuiSetAlpha((float)alpha);
}

void ts_gfx_gui_set_state(int64_t state) {
    GuiSetState((int)(state));
}

int64_t ts_gfx_gui_get_state(void) {
    return (int64_t)(GuiGetState());
}

void ts_gfx_gui_set_font(int64_t font) {
    GuiSetFont(*(Font *)(intptr_t)font);
}

int64_t ts_gfx_gui_get_font(void) {
    Font r = GuiGetFont();
    return tsi_gfx_box(&r, sizeof r);
}

void ts_gfx_gui_set_style(int64_t control, int64_t property, int64_t value) {
    GuiSetStyle((int)(control), (int)(property), (int)(value));
}

int64_t ts_gfx_gui_get_style(int64_t control, int64_t property) {
    return (int64_t)(GuiGetStyle((int)(control), (int)(property)));
}

void ts_gfx_gui_load_style(const char *fileName) {
    GuiLoadStyle(fileName);
}

void ts_gfx_gui_load_style_from_memory(uint8_t *fileData, size_t fileData_len, int64_t dataSize) {
    (void)fileData_len;
    GuiLoadStyleFromMemory((unsigned char *)(void *)fileData, (int)(dataSize));
}

void ts_gfx_gui_load_style_default(void) {
    GuiLoadStyleDefault();
}

void ts_gfx_gui_enable_tooltip(void) {
    GuiEnableTooltip();
}

void ts_gfx_gui_disable_tooltip(void) {
    GuiDisableTooltip();
}

void ts_gfx_gui_set_tooltip(const char *tooltip) {
    GuiSetTooltip(tooltip);
}

ferrits_str ts_gfx_gui_icon_text(int64_t iconId, const char *text) {
    return tsi_gfx_str(GuiIconText((int)(iconId), text));
}

void ts_gfx_gui_set_icon_scale(int64_t scale) {
    GuiSetIconScale((int)(scale));
}

void ts_gfx_gui_draw_icon(int64_t iconId, int64_t posX, int64_t posY, int64_t pixelSize, int64_t color) {
    GuiDrawIcon((int)(iconId), (int)(posX), (int)(posY), (int)(pixelSize), tsi_gfx_color(color));
}

int64_t ts_gfx_gui_get_text_width(const char *text) {
    return (int64_t)(GuiGetTextWidth(text));
}

int64_t ts_gfx_gui_window_box(double bounds_x, double bounds_y, double bounds_width, double bounds_height, const char *title) {
    Rectangle bounds_v;
    bounds_v.x = (float)bounds_x;
    bounds_v.y = (float)bounds_y;
    bounds_v.width = (float)bounds_width;
    bounds_v.height = (float)bounds_height;
    return (int64_t)(GuiWindowBox(bounds_v, title));
}

int64_t ts_gfx_gui_group_box(double bounds_x, double bounds_y, double bounds_width, double bounds_height, const char *text) {
    Rectangle bounds_v;
    bounds_v.x = (float)bounds_x;
    bounds_v.y = (float)bounds_y;
    bounds_v.width = (float)bounds_width;
    bounds_v.height = (float)bounds_height;
    return (int64_t)(GuiGroupBox(bounds_v, text));
}

int64_t ts_gfx_gui_line(double bounds_x, double bounds_y, double bounds_width, double bounds_height, const char *text) {
    Rectangle bounds_v;
    bounds_v.x = (float)bounds_x;
    bounds_v.y = (float)bounds_y;
    bounds_v.width = (float)bounds_width;
    bounds_v.height = (float)bounds_height;
    return (int64_t)(GuiLine(bounds_v, text));
}

int64_t ts_gfx_gui_panel(double bounds_x, double bounds_y, double bounds_width, double bounds_height, const char *text) {
    Rectangle bounds_v;
    bounds_v.x = (float)bounds_x;
    bounds_v.y = (float)bounds_y;
    bounds_v.width = (float)bounds_width;
    bounds_v.height = (float)bounds_height;
    return (int64_t)(GuiPanel(bounds_v, text));
}

int64_t ts_gfx_gui_scroll_panel(double bounds_x, double bounds_y, double bounds_width, double bounds_height, const char *text, double content_x, double content_y, double content_width, double content_height, float *scroll, size_t scroll_len, float *view, size_t view_len) {
    Rectangle bounds_v;
    bounds_v.x = (float)bounds_x;
    bounds_v.y = (float)bounds_y;
    bounds_v.width = (float)bounds_width;
    bounds_v.height = (float)bounds_height;
    Rectangle content_v;
    content_v.x = (float)content_x;
    content_v.y = (float)content_y;
    content_v.width = (float)content_width;
    content_v.height = (float)content_height;
    (void)scroll_len;
    (void)view_len;
    return (int64_t)(GuiScrollPanel(bounds_v, text, content_v, (Vector2 *)(void *)scroll, (Rectangle *)(void *)view));
}

int64_t ts_gfx_gui_label(double bounds_x, double bounds_y, double bounds_width, double bounds_height, const char *text) {
    Rectangle bounds_v;
    bounds_v.x = (float)bounds_x;
    bounds_v.y = (float)bounds_y;
    bounds_v.width = (float)bounds_width;
    bounds_v.height = (float)bounds_height;
    return (int64_t)(GuiLabel(bounds_v, text));
}

int64_t ts_gfx_gui_button(double bounds_x, double bounds_y, double bounds_width, double bounds_height, const char *text) {
    Rectangle bounds_v;
    bounds_v.x = (float)bounds_x;
    bounds_v.y = (float)bounds_y;
    bounds_v.width = (float)bounds_width;
    bounds_v.height = (float)bounds_height;
    return (int64_t)(GuiButton(bounds_v, text));
}

int64_t ts_gfx_gui_label_button(double bounds_x, double bounds_y, double bounds_width, double bounds_height, const char *text) {
    Rectangle bounds_v;
    bounds_v.x = (float)bounds_x;
    bounds_v.y = (float)bounds_y;
    bounds_v.width = (float)bounds_width;
    bounds_v.height = (float)bounds_height;
    return (int64_t)(GuiLabelButton(bounds_v, text));
}

int64_t ts_gfx_gui_toggle(double bounds_x, double bounds_y, double bounds_width, double bounds_height, const char *text, uint8_t *active, size_t active_len) {
    Rectangle bounds_v;
    bounds_v.x = (float)bounds_x;
    bounds_v.y = (float)bounds_y;
    bounds_v.width = (float)bounds_width;
    bounds_v.height = (float)bounds_height;
    (void)active_len;
    return (int64_t)(GuiToggle(bounds_v, text, (bool *)(void *)active));
}

int64_t ts_gfx_gui_toggle_group(double bounds_x, double bounds_y, double bounds_width, double bounds_height, const char *text, int32_t *active, size_t active_len) {
    Rectangle bounds_v;
    bounds_v.x = (float)bounds_x;
    bounds_v.y = (float)bounds_y;
    bounds_v.width = (float)bounds_width;
    bounds_v.height = (float)bounds_height;
    (void)active_len;
    return (int64_t)(GuiToggleGroup(bounds_v, text, (int *)(void *)active));
}

int64_t ts_gfx_gui_toggle_slider(double bounds_x, double bounds_y, double bounds_width, double bounds_height, const char *text, int32_t *active, size_t active_len) {
    Rectangle bounds_v;
    bounds_v.x = (float)bounds_x;
    bounds_v.y = (float)bounds_y;
    bounds_v.width = (float)bounds_width;
    bounds_v.height = (float)bounds_height;
    (void)active_len;
    return (int64_t)(GuiToggleSlider(bounds_v, text, (int *)(void *)active));
}

int64_t ts_gfx_gui_check_box(double bounds_x, double bounds_y, double bounds_width, double bounds_height, const char *text, uint8_t *checked, size_t checked_len) {
    Rectangle bounds_v;
    bounds_v.x = (float)bounds_x;
    bounds_v.y = (float)bounds_y;
    bounds_v.width = (float)bounds_width;
    bounds_v.height = (float)bounds_height;
    (void)checked_len;
    return (int64_t)(GuiCheckBox(bounds_v, text, (bool *)(void *)checked));
}

int64_t ts_gfx_gui_combo_box(double bounds_x, double bounds_y, double bounds_width, double bounds_height, const char *text, int32_t *active, size_t active_len) {
    Rectangle bounds_v;
    bounds_v.x = (float)bounds_x;
    bounds_v.y = (float)bounds_y;
    bounds_v.width = (float)bounds_width;
    bounds_v.height = (float)bounds_height;
    (void)active_len;
    return (int64_t)(GuiComboBox(bounds_v, text, (int *)(void *)active));
}

int64_t ts_gfx_gui_dropdown_box(double bounds_x, double bounds_y, double bounds_width, double bounds_height, const char *text, int32_t *active, size_t active_len, bool editMode) {
    Rectangle bounds_v;
    bounds_v.x = (float)bounds_x;
    bounds_v.y = (float)bounds_y;
    bounds_v.width = (float)bounds_width;
    bounds_v.height = (float)bounds_height;
    (void)active_len;
    return (int64_t)(GuiDropdownBox(bounds_v, text, (int *)(void *)active, editMode));
}

int64_t ts_gfx_gui_spinner(double bounds_x, double bounds_y, double bounds_width, double bounds_height, const char *text, int32_t *value, size_t value_len, int64_t minValue, int64_t maxValue, bool editMode) {
    Rectangle bounds_v;
    bounds_v.x = (float)bounds_x;
    bounds_v.y = (float)bounds_y;
    bounds_v.width = (float)bounds_width;
    bounds_v.height = (float)bounds_height;
    (void)value_len;
    return (int64_t)(GuiSpinner(bounds_v, text, (int *)(void *)value, (int)(minValue), (int)(maxValue), editMode));
}

int64_t ts_gfx_gui_value_box(double bounds_x, double bounds_y, double bounds_width, double bounds_height, const char *text, int32_t *value, size_t value_len, int64_t minValue, int64_t maxValue, bool editMode) {
    Rectangle bounds_v;
    bounds_v.x = (float)bounds_x;
    bounds_v.y = (float)bounds_y;
    bounds_v.width = (float)bounds_width;
    bounds_v.height = (float)bounds_height;
    (void)value_len;
    return (int64_t)(GuiValueBox(bounds_v, text, (int *)(void *)value, (int)(minValue), (int)(maxValue), editMode));
}

int64_t ts_gfx_gui_value_box_float(double bounds_x, double bounds_y, double bounds_width, double bounds_height, const char *text, uint8_t *textValue, size_t textValue_len, float *value, size_t value_len, bool editMode) {
    Rectangle bounds_v;
    bounds_v.x = (float)bounds_x;
    bounds_v.y = (float)bounds_y;
    bounds_v.width = (float)bounds_width;
    bounds_v.height = (float)bounds_height;
    (void)textValue_len;
    (void)value_len;
    return (int64_t)(GuiValueBoxFloat(bounds_v, text, (char *)textValue, (float *)(void *)value, editMode));
}

int64_t ts_gfx_gui_text_box(double bounds_x, double bounds_y, double bounds_width, double bounds_height, uint8_t *text, size_t text_len, int64_t textSize, bool editMode) {
    Rectangle bounds_v;
    bounds_v.x = (float)bounds_x;
    bounds_v.y = (float)bounds_y;
    bounds_v.width = (float)bounds_width;
    bounds_v.height = (float)bounds_height;
    (void)text_len;
    return (int64_t)(GuiTextBox(bounds_v, (char *)text, (int)(textSize), editMode));
}

int64_t ts_gfx_gui_slider(double bounds_x, double bounds_y, double bounds_width, double bounds_height, const char *textLeft, const char *textRight, float *value, size_t value_len, double minValue, double maxValue) {
    Rectangle bounds_v;
    bounds_v.x = (float)bounds_x;
    bounds_v.y = (float)bounds_y;
    bounds_v.width = (float)bounds_width;
    bounds_v.height = (float)bounds_height;
    (void)value_len;
    return (int64_t)(GuiSlider(bounds_v, textLeft, textRight, (float *)(void *)value, (float)minValue, (float)maxValue));
}

int64_t ts_gfx_gui_slider_bar(double bounds_x, double bounds_y, double bounds_width, double bounds_height, const char *textLeft, const char *textRight, float *value, size_t value_len, double minValue, double maxValue) {
    Rectangle bounds_v;
    bounds_v.x = (float)bounds_x;
    bounds_v.y = (float)bounds_y;
    bounds_v.width = (float)bounds_width;
    bounds_v.height = (float)bounds_height;
    (void)value_len;
    return (int64_t)(GuiSliderBar(bounds_v, textLeft, textRight, (float *)(void *)value, (float)minValue, (float)maxValue));
}

int64_t ts_gfx_gui_progress_bar(double bounds_x, double bounds_y, double bounds_width, double bounds_height, const char *textLeft, const char *textRight, float *value, size_t value_len, double minValue, double maxValue) {
    Rectangle bounds_v;
    bounds_v.x = (float)bounds_x;
    bounds_v.y = (float)bounds_y;
    bounds_v.width = (float)bounds_width;
    bounds_v.height = (float)bounds_height;
    (void)value_len;
    return (int64_t)(GuiProgressBar(bounds_v, textLeft, textRight, (float *)(void *)value, (float)minValue, (float)maxValue));
}

int64_t ts_gfx_gui_status_bar(double bounds_x, double bounds_y, double bounds_width, double bounds_height, const char *text) {
    Rectangle bounds_v;
    bounds_v.x = (float)bounds_x;
    bounds_v.y = (float)bounds_y;
    bounds_v.width = (float)bounds_width;
    bounds_v.height = (float)bounds_height;
    return (int64_t)(GuiStatusBar(bounds_v, text));
}

int64_t ts_gfx_gui_dummy_rec(double bounds_x, double bounds_y, double bounds_width, double bounds_height, const char *text) {
    Rectangle bounds_v;
    bounds_v.x = (float)bounds_x;
    bounds_v.y = (float)bounds_y;
    bounds_v.width = (float)bounds_width;
    bounds_v.height = (float)bounds_height;
    return (int64_t)(GuiDummyRec(bounds_v, text));
}

int64_t ts_gfx_gui_grid(double bounds_x, double bounds_y, double bounds_width, double bounds_height, const char *text, double spacing, int64_t subdivs, float *mouseCell, size_t mouseCell_len) {
    Rectangle bounds_v;
    bounds_v.x = (float)bounds_x;
    bounds_v.y = (float)bounds_y;
    bounds_v.width = (float)bounds_width;
    bounds_v.height = (float)bounds_height;
    (void)mouseCell_len;
    return (int64_t)(GuiGrid(bounds_v, text, (float)spacing, (int)(subdivs), (Vector2 *)(void *)mouseCell));
}

int64_t ts_gfx_gui_list_view(double bounds_x, double bounds_y, double bounds_width, double bounds_height, const char *text, int32_t *scrollIndex, size_t scrollIndex_len, int32_t *active, size_t active_len) {
    Rectangle bounds_v;
    bounds_v.x = (float)bounds_x;
    bounds_v.y = (float)bounds_y;
    bounds_v.width = (float)bounds_width;
    bounds_v.height = (float)bounds_height;
    (void)scrollIndex_len;
    (void)active_len;
    return (int64_t)(GuiListView(bounds_v, text, (int *)(void *)scrollIndex, (int *)(void *)active));
}

int64_t ts_gfx_gui_tab_bar(double bounds_x, double bounds_y, double bounds_width, double bounds_height, const char *text, int32_t *hscroll, size_t hscroll_len, int32_t *active, size_t active_len) {
    Rectangle bounds_v;
    bounds_v.x = (float)bounds_x;
    bounds_v.y = (float)bounds_y;
    bounds_v.width = (float)bounds_width;
    bounds_v.height = (float)bounds_height;
    (void)hscroll_len;
    (void)active_len;
    return (int64_t)(GuiTabBar(bounds_v, text, (int *)(void *)hscroll, (int *)(void *)active));
}

int64_t ts_gfx_gui_message_box(double bounds_x, double bounds_y, double bounds_width, double bounds_height, const char *title, const char *message, const char *btnText, int32_t *btnActive, size_t btnActive_len) {
    Rectangle bounds_v;
    bounds_v.x = (float)bounds_x;
    bounds_v.y = (float)bounds_y;
    bounds_v.width = (float)bounds_width;
    bounds_v.height = (float)bounds_height;
    (void)btnActive_len;
    return (int64_t)(GuiMessageBox(bounds_v, title, message, btnText, (int *)(void *)btnActive));
}

int64_t ts_gfx_gui_text_input_box(double bounds_x, double bounds_y, double bounds_width, double bounds_height, const char *title, const char *message, uint8_t *text, size_t text_len, int64_t textSize, const char *btnText, int32_t *btnActive, size_t btnActive_len, uint8_t *secretViewActive, size_t secretViewActive_len) {
    Rectangle bounds_v;
    bounds_v.x = (float)bounds_x;
    bounds_v.y = (float)bounds_y;
    bounds_v.width = (float)bounds_width;
    bounds_v.height = (float)bounds_height;
    (void)text_len;
    (void)btnActive_len;
    (void)secretViewActive_len;
    return (int64_t)(GuiTextInputBox(bounds_v, title, message, (char *)text, (int)(textSize), btnText, (int *)(void *)btnActive, (bool *)(void *)secretViewActive));
}

int64_t ts_gfx_gui_color_picker(double bounds_x, double bounds_y, double bounds_width, double bounds_height, const char *text, double *color, size_t color_len) {
    Rectangle bounds_v;
    bounds_v.x = (float)bounds_x;
    bounds_v.y = (float)bounds_y;
    bounds_v.width = (float)bounds_width;
    bounds_v.height = (float)bounds_height;
    Color color_v = tsi_gfx_read_color(color, color_len);
    return (int64_t)(GuiColorPicker(bounds_v, text, &color_v));
    tsi_gfx_write_color(color, color_len, color_v);
}

int64_t ts_gfx_gui_color_panel(double bounds_x, double bounds_y, double bounds_width, double bounds_height, const char *text, double *color, size_t color_len) {
    Rectangle bounds_v;
    bounds_v.x = (float)bounds_x;
    bounds_v.y = (float)bounds_y;
    bounds_v.width = (float)bounds_width;
    bounds_v.height = (float)bounds_height;
    Color color_v = tsi_gfx_read_color(color, color_len);
    return (int64_t)(GuiColorPanel(bounds_v, text, &color_v));
    tsi_gfx_write_color(color, color_len, color_v);
}

int64_t ts_gfx_gui_color_bar_alpha(double bounds_x, double bounds_y, double bounds_width, double bounds_height, const char *text, float *alpha, size_t alpha_len) {
    Rectangle bounds_v;
    bounds_v.x = (float)bounds_x;
    bounds_v.y = (float)bounds_y;
    bounds_v.width = (float)bounds_width;
    bounds_v.height = (float)bounds_height;
    (void)alpha_len;
    return (int64_t)(GuiColorBarAlpha(bounds_v, text, (float *)(void *)alpha));
}

int64_t ts_gfx_gui_color_bar_hue(double bounds_x, double bounds_y, double bounds_width, double bounds_height, const char *text, float *value, size_t value_len) {
    Rectangle bounds_v;
    bounds_v.x = (float)bounds_x;
    bounds_v.y = (float)bounds_y;
    bounds_v.width = (float)bounds_width;
    bounds_v.height = (float)bounds_height;
    (void)value_len;
    return (int64_t)(GuiColorBarHue(bounds_v, text, (float *)(void *)value));
}

int64_t ts_gfx_gui_color_picker_hsv(double bounds_x, double bounds_y, double bounds_width, double bounds_height, const char *text, float *colorHsv, size_t colorHsv_len) {
    Rectangle bounds_v;
    bounds_v.x = (float)bounds_x;
    bounds_v.y = (float)bounds_y;
    bounds_v.width = (float)bounds_width;
    bounds_v.height = (float)bounds_height;
    (void)colorHsv_len;
    return (int64_t)(GuiColorPickerHSV(bounds_v, text, (Vector3 *)(void *)colorHsv));
}

int64_t ts_gfx_gui_color_panel_hsv(double bounds_x, double bounds_y, double bounds_width, double bounds_height, const char *text, float *colorHsv, size_t colorHsv_len) {
    Rectangle bounds_v;
    bounds_v.x = (float)bounds_x;
    bounds_v.y = (float)bounds_y;
    bounds_v.width = (float)bounds_width;
    bounds_v.height = (float)bounds_height;
    (void)colorHsv_len;
    return (int64_t)(GuiColorPanelHSV(bounds_v, text, (Vector3 *)(void *)colorHsv));
}
