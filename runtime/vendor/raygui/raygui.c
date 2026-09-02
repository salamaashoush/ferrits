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
