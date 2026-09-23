// `tsllvm:raylib/gui`, one wrapper per raylib entry point in it.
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

int32_t ts_gfx_gui_is_locked(void) {
    return GuiIsLocked() ? 1 : 0;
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

void ts_gfx_gui_load_style(TsString *fileName) {
    GuiLoadStyle(tsi_cstr(fileName));
}

void ts_gfx_gui_load_style_from_memory(TsArray *fileData, int64_t dataSize) {
    GuiLoadStyleFromMemory((unsigned char *)tsi_gfx_data(fileData), (int)(dataSize));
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

void ts_gfx_gui_set_tooltip(TsString *tooltip) {
    GuiSetTooltip(tsi_cstr(tooltip));
}

TsString *ts_gfx_gui_icon_text(int64_t iconId, TsString *text) {
    return tsi_gfx_str(GuiIconText((int)(iconId), tsi_cstr(text)));
}

void ts_gfx_gui_set_icon_scale(int64_t scale) {
    GuiSetIconScale((int)(scale));
}

void ts_gfx_gui_draw_icon(int64_t iconId, int64_t posX, int64_t posY, int64_t pixelSize, int64_t color) {
    GuiDrawIcon((int)(iconId), (int)(posX), (int)(posY), (int)(pixelSize), tsi_gfx_color(color));
}

int64_t ts_gfx_gui_get_text_width(TsString *text) {
    return (int64_t)(GuiGetTextWidth(tsi_cstr(text)));
}

int64_t ts_gfx_gui_window_box(double bounds_x, double bounds_y, double bounds_width, double bounds_height, TsString *title) {
    Rectangle bounds_v;
    bounds_v.x = (float)bounds_x;
    bounds_v.y = (float)bounds_y;
    bounds_v.width = (float)bounds_width;
    bounds_v.height = (float)bounds_height;
    return (int64_t)(GuiWindowBox(bounds_v, tsi_cstr(title)));
}

int64_t ts_gfx_gui_group_box(double bounds_x, double bounds_y, double bounds_width, double bounds_height, TsString *text) {
    Rectangle bounds_v;
    bounds_v.x = (float)bounds_x;
    bounds_v.y = (float)bounds_y;
    bounds_v.width = (float)bounds_width;
    bounds_v.height = (float)bounds_height;
    return (int64_t)(GuiGroupBox(bounds_v, tsi_cstr(text)));
}

int64_t ts_gfx_gui_line(double bounds_x, double bounds_y, double bounds_width, double bounds_height, TsString *text) {
    Rectangle bounds_v;
    bounds_v.x = (float)bounds_x;
    bounds_v.y = (float)bounds_y;
    bounds_v.width = (float)bounds_width;
    bounds_v.height = (float)bounds_height;
    return (int64_t)(GuiLine(bounds_v, tsi_cstr(text)));
}

int64_t ts_gfx_gui_panel(double bounds_x, double bounds_y, double bounds_width, double bounds_height, TsString *text) {
    Rectangle bounds_v;
    bounds_v.x = (float)bounds_x;
    bounds_v.y = (float)bounds_y;
    bounds_v.width = (float)bounds_width;
    bounds_v.height = (float)bounds_height;
    return (int64_t)(GuiPanel(bounds_v, tsi_cstr(text)));
}

int64_t ts_gfx_gui_scroll_panel(double bounds_x, double bounds_y, double bounds_width, double bounds_height, TsString *text, double content_x, double content_y, double content_width, double content_height, TsArray *scroll, TsArray *view) {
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
    return (int64_t)(GuiScrollPanel(bounds_v, tsi_cstr(text), content_v, (Vector2 *)tsi_gfx_data(scroll), (Rectangle *)tsi_gfx_data(view)));
}

int64_t ts_gfx_gui_label(double bounds_x, double bounds_y, double bounds_width, double bounds_height, TsString *text) {
    Rectangle bounds_v;
    bounds_v.x = (float)bounds_x;
    bounds_v.y = (float)bounds_y;
    bounds_v.width = (float)bounds_width;
    bounds_v.height = (float)bounds_height;
    return (int64_t)(GuiLabel(bounds_v, tsi_cstr(text)));
}

int64_t ts_gfx_gui_button(double bounds_x, double bounds_y, double bounds_width, double bounds_height, TsString *text) {
    Rectangle bounds_v;
    bounds_v.x = (float)bounds_x;
    bounds_v.y = (float)bounds_y;
    bounds_v.width = (float)bounds_width;
    bounds_v.height = (float)bounds_height;
    return (int64_t)(GuiButton(bounds_v, tsi_cstr(text)));
}

int64_t ts_gfx_gui_label_button(double bounds_x, double bounds_y, double bounds_width, double bounds_height, TsString *text) {
    Rectangle bounds_v;
    bounds_v.x = (float)bounds_x;
    bounds_v.y = (float)bounds_y;
    bounds_v.width = (float)bounds_width;
    bounds_v.height = (float)bounds_height;
    return (int64_t)(GuiLabelButton(bounds_v, tsi_cstr(text)));
}

int64_t ts_gfx_gui_toggle(double bounds_x, double bounds_y, double bounds_width, double bounds_height, TsString *text, TsArray *active) {
    Rectangle bounds_v;
    bounds_v.x = (float)bounds_x;
    bounds_v.y = (float)bounds_y;
    bounds_v.width = (float)bounds_width;
    bounds_v.height = (float)bounds_height;
    return (int64_t)(GuiToggle(bounds_v, tsi_cstr(text), (bool *)tsi_gfx_data(active)));
}

int64_t ts_gfx_gui_toggle_group(double bounds_x, double bounds_y, double bounds_width, double bounds_height, TsString *text, TsArray *active) {
    Rectangle bounds_v;
    bounds_v.x = (float)bounds_x;
    bounds_v.y = (float)bounds_y;
    bounds_v.width = (float)bounds_width;
    bounds_v.height = (float)bounds_height;
    return (int64_t)(GuiToggleGroup(bounds_v, tsi_cstr(text), (int *)tsi_gfx_data(active)));
}

int64_t ts_gfx_gui_toggle_slider(double bounds_x, double bounds_y, double bounds_width, double bounds_height, TsString *text, TsArray *active) {
    Rectangle bounds_v;
    bounds_v.x = (float)bounds_x;
    bounds_v.y = (float)bounds_y;
    bounds_v.width = (float)bounds_width;
    bounds_v.height = (float)bounds_height;
    return (int64_t)(GuiToggleSlider(bounds_v, tsi_cstr(text), (int *)tsi_gfx_data(active)));
}

int64_t ts_gfx_gui_check_box(double bounds_x, double bounds_y, double bounds_width, double bounds_height, TsString *text, TsArray *checked) {
    Rectangle bounds_v;
    bounds_v.x = (float)bounds_x;
    bounds_v.y = (float)bounds_y;
    bounds_v.width = (float)bounds_width;
    bounds_v.height = (float)bounds_height;
    return (int64_t)(GuiCheckBox(bounds_v, tsi_cstr(text), (bool *)tsi_gfx_data(checked)));
}

int64_t ts_gfx_gui_combo_box(double bounds_x, double bounds_y, double bounds_width, double bounds_height, TsString *text, TsArray *active) {
    Rectangle bounds_v;
    bounds_v.x = (float)bounds_x;
    bounds_v.y = (float)bounds_y;
    bounds_v.width = (float)bounds_width;
    bounds_v.height = (float)bounds_height;
    return (int64_t)(GuiComboBox(bounds_v, tsi_cstr(text), (int *)tsi_gfx_data(active)));
}

int64_t ts_gfx_gui_dropdown_box(double bounds_x, double bounds_y, double bounds_width, double bounds_height, TsString *text, TsArray *active, int32_t editMode) {
    Rectangle bounds_v;
    bounds_v.x = (float)bounds_x;
    bounds_v.y = (float)bounds_y;
    bounds_v.width = (float)bounds_width;
    bounds_v.height = (float)bounds_height;
    return (int64_t)(GuiDropdownBox(bounds_v, tsi_cstr(text), (int *)tsi_gfx_data(active), (editMode != 0)));
}

int64_t ts_gfx_gui_spinner(double bounds_x, double bounds_y, double bounds_width, double bounds_height, TsString *text, TsArray *value, int64_t minValue, int64_t maxValue, int32_t editMode) {
    Rectangle bounds_v;
    bounds_v.x = (float)bounds_x;
    bounds_v.y = (float)bounds_y;
    bounds_v.width = (float)bounds_width;
    bounds_v.height = (float)bounds_height;
    return (int64_t)(GuiSpinner(bounds_v, tsi_cstr(text), (int *)tsi_gfx_data(value), (int)(minValue), (int)(maxValue), (editMode != 0)));
}

int64_t ts_gfx_gui_value_box(double bounds_x, double bounds_y, double bounds_width, double bounds_height, TsString *text, TsArray *value, int64_t minValue, int64_t maxValue, int32_t editMode) {
    Rectangle bounds_v;
    bounds_v.x = (float)bounds_x;
    bounds_v.y = (float)bounds_y;
    bounds_v.width = (float)bounds_width;
    bounds_v.height = (float)bounds_height;
    return (int64_t)(GuiValueBox(bounds_v, tsi_cstr(text), (int *)tsi_gfx_data(value), (int)(minValue), (int)(maxValue), (editMode != 0)));
}

int64_t ts_gfx_gui_value_box_float(double bounds_x, double bounds_y, double bounds_width, double bounds_height, TsString *text, TsArray *textValue, TsArray *value, int32_t editMode) {
    Rectangle bounds_v;
    bounds_v.x = (float)bounds_x;
    bounds_v.y = (float)bounds_y;
    bounds_v.width = (float)bounds_width;
    bounds_v.height = (float)bounds_height;
    return (int64_t)(GuiValueBoxFloat(bounds_v, tsi_cstr(text), (char *)tsi_gfx_data(textValue), (float *)tsi_gfx_data(value), (editMode != 0)));
}

int64_t ts_gfx_gui_text_box(double bounds_x, double bounds_y, double bounds_width, double bounds_height, TsArray *text, int64_t textSize, int32_t editMode) {
    Rectangle bounds_v;
    bounds_v.x = (float)bounds_x;
    bounds_v.y = (float)bounds_y;
    bounds_v.width = (float)bounds_width;
    bounds_v.height = (float)bounds_height;
    return (int64_t)(GuiTextBox(bounds_v, (char *)tsi_gfx_data(text), (int)(textSize), (editMode != 0)));
}

int64_t ts_gfx_gui_slider(double bounds_x, double bounds_y, double bounds_width, double bounds_height, TsString *textLeft, TsString *textRight, TsArray *value, double minValue, double maxValue) {
    Rectangle bounds_v;
    bounds_v.x = (float)bounds_x;
    bounds_v.y = (float)bounds_y;
    bounds_v.width = (float)bounds_width;
    bounds_v.height = (float)bounds_height;
    return (int64_t)(GuiSlider(bounds_v, tsi_cstr(textLeft), tsi_cstr(textRight), (float *)tsi_gfx_data(value), (float)minValue, (float)maxValue));
}

int64_t ts_gfx_gui_slider_bar(double bounds_x, double bounds_y, double bounds_width, double bounds_height, TsString *textLeft, TsString *textRight, TsArray *value, double minValue, double maxValue) {
    Rectangle bounds_v;
    bounds_v.x = (float)bounds_x;
    bounds_v.y = (float)bounds_y;
    bounds_v.width = (float)bounds_width;
    bounds_v.height = (float)bounds_height;
    return (int64_t)(GuiSliderBar(bounds_v, tsi_cstr(textLeft), tsi_cstr(textRight), (float *)tsi_gfx_data(value), (float)minValue, (float)maxValue));
}

int64_t ts_gfx_gui_progress_bar(double bounds_x, double bounds_y, double bounds_width, double bounds_height, TsString *textLeft, TsString *textRight, TsArray *value, double minValue, double maxValue) {
    Rectangle bounds_v;
    bounds_v.x = (float)bounds_x;
    bounds_v.y = (float)bounds_y;
    bounds_v.width = (float)bounds_width;
    bounds_v.height = (float)bounds_height;
    return (int64_t)(GuiProgressBar(bounds_v, tsi_cstr(textLeft), tsi_cstr(textRight), (float *)tsi_gfx_data(value), (float)minValue, (float)maxValue));
}

int64_t ts_gfx_gui_status_bar(double bounds_x, double bounds_y, double bounds_width, double bounds_height, TsString *text) {
    Rectangle bounds_v;
    bounds_v.x = (float)bounds_x;
    bounds_v.y = (float)bounds_y;
    bounds_v.width = (float)bounds_width;
    bounds_v.height = (float)bounds_height;
    return (int64_t)(GuiStatusBar(bounds_v, tsi_cstr(text)));
}

int64_t ts_gfx_gui_dummy_rec(double bounds_x, double bounds_y, double bounds_width, double bounds_height, TsString *text) {
    Rectangle bounds_v;
    bounds_v.x = (float)bounds_x;
    bounds_v.y = (float)bounds_y;
    bounds_v.width = (float)bounds_width;
    bounds_v.height = (float)bounds_height;
    return (int64_t)(GuiDummyRec(bounds_v, tsi_cstr(text)));
}

int64_t ts_gfx_gui_grid(double bounds_x, double bounds_y, double bounds_width, double bounds_height, TsString *text, double spacing, int64_t subdivs, TsArray *mouseCell) {
    Rectangle bounds_v;
    bounds_v.x = (float)bounds_x;
    bounds_v.y = (float)bounds_y;
    bounds_v.width = (float)bounds_width;
    bounds_v.height = (float)bounds_height;
    return (int64_t)(GuiGrid(bounds_v, tsi_cstr(text), (float)spacing, (int)(subdivs), (Vector2 *)tsi_gfx_data(mouseCell)));
}

int64_t ts_gfx_gui_list_view(double bounds_x, double bounds_y, double bounds_width, double bounds_height, TsString *text, TsArray *scrollIndex, TsArray *active) {
    Rectangle bounds_v;
    bounds_v.x = (float)bounds_x;
    bounds_v.y = (float)bounds_y;
    bounds_v.width = (float)bounds_width;
    bounds_v.height = (float)bounds_height;
    return (int64_t)(GuiListView(bounds_v, tsi_cstr(text), (int *)tsi_gfx_data(scrollIndex), (int *)tsi_gfx_data(active)));
}

int64_t ts_gfx_gui_tab_bar(double bounds_x, double bounds_y, double bounds_width, double bounds_height, TsString *text, TsArray *hscroll, TsArray *active) {
    Rectangle bounds_v;
    bounds_v.x = (float)bounds_x;
    bounds_v.y = (float)bounds_y;
    bounds_v.width = (float)bounds_width;
    bounds_v.height = (float)bounds_height;
    return (int64_t)(GuiTabBar(bounds_v, tsi_cstr(text), (int *)tsi_gfx_data(hscroll), (int *)tsi_gfx_data(active)));
}

int64_t ts_gfx_gui_message_box(double bounds_x, double bounds_y, double bounds_width, double bounds_height, TsString *title, TsString *message, TsString *btnText, TsArray *btnActive) {
    Rectangle bounds_v;
    bounds_v.x = (float)bounds_x;
    bounds_v.y = (float)bounds_y;
    bounds_v.width = (float)bounds_width;
    bounds_v.height = (float)bounds_height;
    return (int64_t)(GuiMessageBox(bounds_v, tsi_cstr(title), tsi_cstr(message), tsi_cstr(btnText), (int *)tsi_gfx_data(btnActive)));
}

int64_t ts_gfx_gui_text_input_box(double bounds_x, double bounds_y, double bounds_width, double bounds_height, TsString *title, TsString *message, TsArray *text, int64_t textSize, TsString *btnText, TsArray *btnActive, TsArray *secretViewActive) {
    Rectangle bounds_v;
    bounds_v.x = (float)bounds_x;
    bounds_v.y = (float)bounds_y;
    bounds_v.width = (float)bounds_width;
    bounds_v.height = (float)bounds_height;
    return (int64_t)(GuiTextInputBox(bounds_v, tsi_cstr(title), tsi_cstr(message), (char *)tsi_gfx_data(text), (int)(textSize), tsi_cstr(btnText), (int *)tsi_gfx_data(btnActive), (bool *)tsi_gfx_data(secretViewActive)));
}

int64_t ts_gfx_gui_color_picker(double bounds_x, double bounds_y, double bounds_width, double bounds_height, TsString *text, TsArray *color) {
    Rectangle bounds_v;
    bounds_v.x = (float)bounds_x;
    bounds_v.y = (float)bounds_y;
    bounds_v.width = (float)bounds_width;
    bounds_v.height = (float)bounds_height;
    Color color_v = tsi_gfx_read_color(color);
    return (int64_t)(GuiColorPicker(bounds_v, tsi_cstr(text), &color_v));
    tsi_gfx_write_color(color, color_v);
}

int64_t ts_gfx_gui_color_panel(double bounds_x, double bounds_y, double bounds_width, double bounds_height, TsString *text, TsArray *color) {
    Rectangle bounds_v;
    bounds_v.x = (float)bounds_x;
    bounds_v.y = (float)bounds_y;
    bounds_v.width = (float)bounds_width;
    bounds_v.height = (float)bounds_height;
    Color color_v = tsi_gfx_read_color(color);
    return (int64_t)(GuiColorPanel(bounds_v, tsi_cstr(text), &color_v));
    tsi_gfx_write_color(color, color_v);
}

int64_t ts_gfx_gui_color_bar_alpha(double bounds_x, double bounds_y, double bounds_width, double bounds_height, TsString *text, TsArray *alpha) {
    Rectangle bounds_v;
    bounds_v.x = (float)bounds_x;
    bounds_v.y = (float)bounds_y;
    bounds_v.width = (float)bounds_width;
    bounds_v.height = (float)bounds_height;
    return (int64_t)(GuiColorBarAlpha(bounds_v, tsi_cstr(text), (float *)tsi_gfx_data(alpha)));
}

int64_t ts_gfx_gui_color_bar_hue(double bounds_x, double bounds_y, double bounds_width, double bounds_height, TsString *text, TsArray *value) {
    Rectangle bounds_v;
    bounds_v.x = (float)bounds_x;
    bounds_v.y = (float)bounds_y;
    bounds_v.width = (float)bounds_width;
    bounds_v.height = (float)bounds_height;
    return (int64_t)(GuiColorBarHue(bounds_v, tsi_cstr(text), (float *)tsi_gfx_data(value)));
}

int64_t ts_gfx_gui_color_picker_hsv(double bounds_x, double bounds_y, double bounds_width, double bounds_height, TsString *text, TsArray *colorHsv) {
    Rectangle bounds_v;
    bounds_v.x = (float)bounds_x;
    bounds_v.y = (float)bounds_y;
    bounds_v.width = (float)bounds_width;
    bounds_v.height = (float)bounds_height;
    return (int64_t)(GuiColorPickerHSV(bounds_v, tsi_cstr(text), (Vector3 *)tsi_gfx_data(colorHsv)));
}

int64_t ts_gfx_gui_color_panel_hsv(double bounds_x, double bounds_y, double bounds_width, double bounds_height, TsString *text, TsArray *colorHsv) {
    Rectangle bounds_v;
    bounds_v.x = (float)bounds_x;
    bounds_v.y = (float)bounds_y;
    bounds_v.width = (float)bounds_width;
    bounds_v.height = (float)bounds_height;
    return (int64_t)(GuiColorPanelHSV(bounds_v, tsi_cstr(text), (Vector3 *)tsi_gfx_data(colorHsv)));
}
