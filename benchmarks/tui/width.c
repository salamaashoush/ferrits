// The width of fifteen grapheme clusters, as the vendored termbox2 measures
// them.
//
// The options come from the header, which forces them; see the note beside the
// `TB_LIB_OPTS` block in `runtime/vendor/termbox2/termbox2.h`. Nothing here
// sets one, so this file cannot be the translation unit that disagrees.
#define TB_IMPL
#include "termbox2.h"

#include "widths.h"

int main(void) {
    int bad = 0;
    if (tb_init() != TB_OK) {
        fprintf(stderr, "the terminal could not be opened\n");
        return 2;
    }
    for (int i = 0; i < NCASES; i++) {
        size_t w = 0;
        tb_clear();
        tb_print_ex(0, 0, TB_DEFAULT, TB_DEFAULT, &w, CASES[i].s);
        int ok = (int)w == CASES[i].expect;
        if (!ok) bad++;
        fprintf(stderr, "%-26s expect=%d got=%zu %s\n", CASES[i].name,
                CASES[i].expect, w, ok ? "" : "  <-- MISMATCH");
    }
    tb_shutdown();
    fprintf(stderr, "%d of %d\n", NCASES - bad, NCASES);
    return bad == 0 ? 0 : 1;
}
