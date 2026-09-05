// A pattern that was not known where it was written.
//
// `crates/tsllvm/src/regex/` compiles a literal pattern to its own function, which is what
// every pattern in a program that spells them out gets. A pattern built at run
// time cannot have one, so it is parsed and matched here instead.
//
// The subset and the semantics are the compiled path's, deliberately and
// exactly: `new RegExp("a+")` and `/a+/` are the same question and have to give
// the same answer, and two engines under one program is a divergence waiting to
// be found. What that costs is this file mirroring `crates/tsllvm/src/regex/mod.rs`, which
// `runtime/tests/regexp_test.c` is what holds together.
//
// What it does not do is what the compiled path also refuses: a backreference
// and a lookaround need a backtracking stack. There the refusal is a compile
// error naming it; here the pattern is not known until it arrives, so it is a
// `SyntaxError` naming the same thing.

#ifndef TS_REGEXP_H
#define TS_REGEXP_H

#include <stdint.h>

#include "text.h"

// The decoder the compiled matcher uses, shared so both paths read a character
// the same way: the code point in the high bits and its width in the low three.
int64_t ts_re_cp(const char *at, int64_t len, int64_t pos);

// Why the last `ts_regexp_new` answered NULL.
const char *tsi_regexp_error(void);

typedef struct TsRegExp TsRegExp;

// NULL and a message left in `err` when the pattern is not one this can match.
// The caller turns that into the thrown `SyntaxError`.
// Throws where the pattern is not one this can match, the same sentence a
// pattern written down is refused with at compile time.
TsRegExp *ts_regexp_new(TsString *source, TsString *flags);

// The same without the throw, for the runtime's own tests.
TsRegExp *tsi_regexp_try(TsString *source, TsString *flags);

// A second object over the same pattern, with `lastIndex` back at zero, which
// is what node's structured clone of a `RegExp` answers. `share` says the
// copy is bound for another thread, so the two strings it takes a reference
// on are marked shared and counted atomically from then on.
TsRegExp *tsi_regexp_clone(TsRegExp *r, int32_t share);

// The same object over a matcher the compiler wrote, for a pattern that was
// statically known even though it was spelled as a constructor call.
TsRegExp *ts_regexp_new_compiled(TsString *source, TsString *flags, void *fn, int32_t groups,
                                 TsString *names);

// What `runtime/regex.c` runs a dynamic pattern through. `caps` takes the whole
// match and every group as byte offsets, exactly as an emitted matcher fills it.
int64_t tsi_regexp_find(TsRegExp *r, const char *d, int64_t len, int64_t from, int ascii,
                        int64_t *caps);
int32_t tsi_regexp_groups(TsRegExp *r);

// Each group's name in group order, NUL-separated, or null for none.
const char *tsi_regexp_names(TsRegExp *r);

// A global pattern's cursor, which `exec` moves exactly as `test` does.
int64_t tsi_regexp_cursor(TsRegExp *r, TsString *subject);
void tsi_regexp_reset(TsRegExp *r);
void tsi_regexp_advance(TsRegExp *r, TsString *subject, int64_t start, int64_t end);

void ts_regexp_dup(TsRegExp *r);
void ts_regexp_drop(TsRegExp *r);

int32_t ts_regexp_test(TsRegExp *r, TsString *subject);
// The byte offset of the first match at or after `from`, or -1.
int64_t ts_regexp_search(TsRegExp *r, TsString *subject);

TsString *ts_regexp_to_str(TsRegExp *r);
TsString *ts_regexp_source(TsRegExp *r);
TsString *ts_regexp_flags(TsRegExp *r);
int32_t ts_regexp_global(TsRegExp *r);
int32_t ts_regexp_ignore_case(TsRegExp *r);
int32_t ts_regexp_multiline(TsRegExp *r);
int32_t ts_regexp_dot_all(TsRegExp *r);
int32_t ts_regexp_sticky(TsRegExp *r);
int32_t ts_regexp_unicode(TsRegExp *r);
int32_t ts_regexp_has_indices(TsRegExp *r);
TsString *ts_regexp_escape(TsString *s);
int64_t ts_regexp_last_index(TsRegExp *r);
void ts_regexp_set_last_index(TsRegExp *r, double v);

#endif
