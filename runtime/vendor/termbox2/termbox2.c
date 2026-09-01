// termbox2's implementation, as a translation unit of its own.
//
// The header is the whole library and it emits its definitions where `TB_IMPL`
// is set, so this file is the one place that sets it. Everything else includes
// the same header and sees declarations.
//
// No options here on purpose: the vendored header forces `TB_OPT_ATTR_W` and
// `TB_OPT_EGC` itself, so no unit can disagree with this one about the width of
// `uintattr_t` or about whether a cell carries a cluster.
#define TB_IMPL
#include "termbox2.h"
