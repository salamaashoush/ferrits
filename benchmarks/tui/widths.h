// The fifteen cases a terminal renderer has to get right, and the column count
// kitty, foot, wezterm and ghostty all actually render for each.
//
// `expect` is what those four draw, not what any specification settles: the
// standards are contested here and the terminals are the ground truth. Three of
// these were wrong in termbox2 as it shipped and are wrong in termpaint too, so
// there was no library to copy the answers from.
#ifndef WIDTHS_H
#define WIDTHS_H
struct wcase { const char *name; const char *s; int expect; };
static const struct wcase CASES[] = {
    {"ascii 'abc'",            "abc", 3},
    {"CJK U+4E2D U+6587",      "\xe4\xb8\xad\xe6\x96\x87", 4},
    {"Hangul U+D55C U+AD6D",   "\xed\x95\x9c\xea\xb5\xad", 4},
    {"combining e+acute",      "e\xcc\x81", 1},
    {"combining a+ring+dot",   "a\xcc\x8a\xcc\xa3", 1},
    {"emoji U+1F680 rocket",   "\xf0\x9f\x9a\x80", 2},
    {"emoji U+26A0 warn",      "\xe2\x9a\xa0", 1},
    {"emoji VS16 U+26A0+FE0F", "\xe2\x9a\xa0\xef\xb8\x8f", 2},
    {"ZWJ family",             "\xf0\x9f\x91\xa8\xe2\x80\x8d\xf0\x9f\x91\xa9\xe2\x80\x8d\xf0\x9f\x91\xa7", 2},
    {"flag DE regional",       "\xf0\x9f\x87\xa9\xf0\x9f\x87\xaa", 2},
    {"skin tone thumbs",       "\xf0\x9f\x91\x8d\xf0\x9f\x8f\xbd", 2},
    {"box drawing",            "\xe2\x94\x82\xe2\x95\x94\xe2\x95\x90", 3},
    {"shade blocks",           "\xe2\x96\x88\xe2\x96\x93\xe2\x96\x92", 3},
    {"arabic RTL",             "\xd8\xa7\xd9\x84\xd8\xb9", 3},
    {"zero width space",       "a\xe2\x80\x8b" "b", 2},
};
#define NCASES ((int)(sizeof(CASES)/sizeof(CASES[0])))
#endif
