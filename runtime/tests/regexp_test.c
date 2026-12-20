// The runtime matcher, held against the compiled one.
//
// `crates/ferrits/src/regex/` compiles a pattern written down where it is used; `runtime/
// regexp.c` matches one that arrives as a string. They have to agree, because
// `new RegExp("a+")` and `/a+/` are the same question, and two engines under
// one program is a divergence waiting to be found.
//
// Every case below is also in `examples/regex.ts`, which `just conformance` runs
// against node. So a disagreement fails here, and a disagreement with node
// fails there, and neither engine can drift on its own.

#include <stdint.h>
#include <stdio.h>
#include <string.h>

#include "../regexp.h"
#include "../text.h"

static int failures;

static TsString *S(const char *s) { return ts_str_new_lit(s); }

static void check(const char *pattern, const char *flags, const char *subject, int want) {
  TsString *p = S(pattern), *f = S(flags), *s = S(subject);
  TsRegExp *re = ts_regexp_new(p, f);
  if (!re) {
    printf("FAIL  /%s/%s did not compile: %s\n", pattern, flags, tsi_regexp_error());
    failures++;
  } else {
    int got = ts_regexp_test(re, s) ? 1 : 0;
    if (got != want) {
      printf("FAIL  /%s/%s against \"%s\": got %d, wanted %d\n", pattern, flags, subject, got,
             want);
      failures++;
    }
    ts_regexp_drop(re);
  }
  ts_str_drop(p);
  ts_str_drop(f);
  ts_str_drop(s);
}

static void search(const char *pattern, const char *subject, int64_t want) {
  TsString *p = S(pattern), *f = S(""), *s = S(subject);
  TsRegExp *re = ts_regexp_new(p, f);
  if (!re) {
    printf("FAIL  /%s/ did not compile: %s\n", pattern, tsi_regexp_error());
    failures++;
  } else {
    int64_t got = ts_regexp_search(re, s);
    if (got != want) {
      printf("FAIL  /%s/ over \"%s\": found at %lld, wanted %lld\n", pattern, subject,
             (long long)got, (long long)want);
      failures++;
    }
    ts_regexp_drop(re);
  }
  ts_str_drop(p);
  ts_str_drop(f);
  ts_str_drop(s);
}

// A pattern outside the subset answers NULL and says which construct it was.
static void refused(const char *pattern) {
  TsString *p = S(pattern), *f = S("");
  TsRegExp *re = tsi_regexp_try(p, f);
  if (re) {
    printf("FAIL  /%s/ compiled, and should have been refused\n", pattern);
    failures++;
    ts_regexp_drop(re);
  }
  ts_str_drop(p);
  ts_str_drop(f);
}

int main(void) {
  // Anchors, which is what `^-\d` in a command line is.
  check("^-\\d", "", "-42", 1);
  check("^-\\d", "", "-x", 0);
  check("^-\\d", "", "42", 0);
  check("^-\\d", "", "x-4", 0);

  // A count over one character, greedy and lazy, and the walk back that lets
  // what follows it match.
  check("a{2,3}b", "", "aaab", 1);
  check("a{2,3}b", "", "ab", 0);
  check("a+?b", "", "aaab", 1);
  check("a*b", "", "b", 1);
  check("a{2}", "", "a", 0);
  check("a{2}", "", "aa", 1);

  // Alternation, where each branch carries what follows it.
  check("(ab|a)c", "", "ac", 1);
  check("(ab|a)c", "", "abc", 1);
  check("(ab|a)c", "", "bc", 0);

  // Classes, negated classes, and the escapes that stand for a set.
  check("[^a-zA-Z0-9_]", "", "some.name", 1);
  check("[^a-zA-Z0-9_]", "", "somename", 0);
  check("\\s+", "", "a   b", 1);
  check("\\s+", "", "ab", 0);
  check("[0-9;]*m", "", "31m", 1);

  // Word boundaries.
  check("\\bfoo\\b", "", "a foo b", 1);
  check("\\bfoo\\b", "", "afoob", 0);
  check("\\Bfoo", "", "afoo", 1);

  // The end anchor, and `m` moving both to a line break.
  check("x$", "", "ax", 1);
  check("x$", "", "axb", 0);
  check("^b", "m", "a\nb", 1);
  check("^b", "", "a\nb", 0);

  // `i` folds both cases, including inside a class.
  check("abc", "i", "ABC", 1);
  check("[a-c]+", "i", "ABC", 1);
  check("abc", "", "ABC", 0);

  // `.` stops at a line break unless `s` says otherwise.
  check("a.b", "", "a\nb", 0);
  check("a.b", "s", "a\nb", 1);
  check("a.b", "", "axb", 1);

  // Above ASCII, where a character is more than one byte: the count has to walk
  // back to a character boundary rather than a byte.
  check("\\u00e9+x", "", "ééx", 1);
  check("[à-ÿ]+", "", "é", 1);
  check("^.$", "", "é", 1);

  // Where the match begins, which is what a search answers.
  search("b", "abc", 1);
  search("z", "abc", -1);
  search("ERROR_\\d+", "xxxxx ERROR_42", 6);
  // Long enough that the prefilter takes the call rather than the walk, which
  // is the branch a short subject never reaches.
  search("Q", "..........................................................Q", 58);
  search("Q", "..........................................................", -1);

  // Outside the tree, matched by libregexp rather than refused: a
  // backreference, lookaround, a count over a group, and `u`.
  check("(a)\\1", "", "xaa", 1);
  check("(a)\\1", "", "xab", 0);
  check("foo(?=bar)", "", "foobar", 1);
  check("foo(?=bar)", "", "foobaz", 0);
  check("(?<=bar)foo", "", "barfoo", 1);
  check("(?<=bar)foo", "", "bazfoo", 0);
  check("(ab)+c", "", "xababc", 1);
  check("(ab)+c", "", "xac", 0);
  check("^\\p{Lu}$", "u", "\xc3\x89", 1);
  search("(?<!x)y", "xyay", 3);

  // Not a pattern at all, which both engines refuse.
  refused("a{3,1}");
  refused("[a-");
  refused("(a");
  refused("a)");
  refused("*a");
  refused("a\\");

  if (failures == 0) printf("ok    regexp: the runtime matcher agrees with the compiled one\n");
  return failures ? 1 : 0;
}
