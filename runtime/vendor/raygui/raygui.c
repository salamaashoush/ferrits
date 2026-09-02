// raygui's one translation unit.
//
// The library is its header: everything is `static` or behind
// `RAYGUI_IMPLEMENTATION`, and this is the only place that asks for the second.
// It is a vendored unit rather than one of ours so that raygui's own warnings
// are not this project's to answer, exactly as termbox2 and zlib-ng are.
//
// `RAYGUI_IMPLEMENTATION` needs raylib's own declarations in front of it, which
// is why `raylib.h` comes first.
#include "raylib.h"

#define RAYGUI_IMPLEMENTATION
#include "raygui.h"

// The result codes a control answers, which `lib/gfx/gui.ts` reads as a mask.
//
// raygui returns a bitmask and not a value: a text box sets one bit for a click
// into the field and another for a keystroke, and a tab bar one for a selection
// change and another for a close request. Reading either as a value is a wrong
// answer that looks like a right one -- a field bound that way leaves edit mode
// on the first letter typed -- so the numbers are held here rather than
// trusted. A raygui update that renumbers them fails this build instead of the
// interaction.
static_assert(RESULT_PRESSED == 1, "PRESSED in lib/gfx/gui.ts");
static_assert(RESULT_CHANGED == 2, "CHANGED in lib/gfx/gui.ts");
static_assert(RESULT_TAB_CLOSE == 4, "TAB_CLOSE in lib/gfx/gui.ts");

// The icon geometry, which raygui defines only inside its implementation and
// which `runtime/gfx.c` needs to know how long `GuiGetIcons` is.
//
// Exported from here rather than written down there, so a raygui update that
// changes either number changes it in one place. There is no function to ask,
// and guessing would be a `memcpy` of the wrong length.
const int tsi_raygui_icon_max = RAYGUI_ICON_MAX_ICONS;
const int tsi_raygui_icon_words = RAYGUI_ICON_DATA_ELEMENTS;
