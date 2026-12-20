// The matcher for a pattern that was not known where it was written.
//
// `runtime/regexp.h` carries why this exists and why it mirrors
// `crates/ferrits/src/regex/mod.rs` rather than being an engine of its own choosing.
//
// The shape is the compiled path's. A pattern is a tree, matched by walking it:
// a class is one character's test, an alternation tries its branches in order,
// and a quantifier over a single character is a count and a walk back. None of
// those needs a backtracking stack that grows with the subject, so the
// recursion here is bounded by how deeply the *pattern* nests and never by how
// long the subject is. That is the same property that lets the compiled path
// emit straight-line code. A pattern that needs the stack, a backreference
// or lookaround or a count over a group, goes to libregexp below instead.
//
// What makes it fast is not the walk. It is that a pattern whose alternatives
// all begin on one literal byte skips to the next one with `memchr` instead of
// attempting every position, which is what grep and ripgrep both spend their
// speed on and what a long subject makes the whole cost.

#include "rt.h"
#include "buf.h"
#include "text.h"
#include "regexp.h"
#include "except.h"

#include "libregexp.h"

#include <stdatomic.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

// ------------------------------------------------------------------ the tree

enum { RE_CLASS, RE_START, RE_END, RE_BOUND, RE_REPEAT, RE_GROUP };

// How much of a leading literal is worth carrying. Past this the search is
// already selective enough that the rest buys nothing.
#define TS_RE_PREFIX_MAX 16

typedef struct {
  uint32_t lo, hi;
} Range;

typedef struct {
  Range *ranges;
  uint32_t n;
  uint8_t negated;
  // Whether every code point this admits is below 128, which is what lets a
  // count over it walk back by arithmetic instead of remembering where each
  // repetition ended.
  uint8_t ascii;
  // Membership for the ASCII range with negation already applied, so a test is
  // a shift and a mask rather than a walk of the ranges. `\w` and
  // `[^a-zA-Z0-9_]` are four ranges each and are tested once per character of
  // every attempt, which is the interpreter's innermost loop.
  uint64_t map[2];
  // The ASCII characters this set does *not* admit, when there are few enough
  // to look for. A count over `.` or `[^x]` runs until one of these, and
  // finding it beats walking to it: `memchr` reads thirty-two bytes an
  // instruction where the bitmap reads one.
  uint8_t stop[2];
  uint8_t nstop;
} Set;

typedef struct Node Node;

typedef struct {
  Node **seq;
  uint32_t *len;
  uint32_t n;
} Alts;

struct Node {
  uint8_t kind;
  // RE_BOUND: whether it is `\B` rather than `\b`.
  uint8_t negate;
  // RE_REPEAT: whether the count starts long and walks back.
  uint8_t greedy;
  Set set;
  // RE_REPEAT. `max` is UINT32_MAX for an unbounded count.
  uint32_t min, max;
  // RE_GROUP. Zero for a group that does not capture.
  uint32_t index;
  Alts group;
};

// Every allocation the tree is made of, with its size, so releasing it is one
// walk of a list rather than a walk of the tree. A tree freed by walking itself
// is a second traversal that has to agree with the first about what owns what,
// and this one cannot disagree.
typedef struct {
  void *p;
  size_t n;
} Block;

struct TsRegExp {
  int32_t rc;
  int32_t kind;
  TsString *source;
  TsString *flags_text;
  Alts alts;
  uint32_t groups;
  uint8_t global, ignore_case, multiline, dot_all, sticky;
  // The literal every match has to begin with, when there is one. One byte was
  // enough while the byte was rare; where it is not, the pattern's whole
  // leading literal is what separates a candidate from a match. `/zeta$/` over
  // a 26 MB corpus has 686,130 positions holding `z` and 28,943 holding `zeta`,
  // and the difference is an attempt at each of them.
  char prefix[TS_RE_PREFIX_MAX];
  uint8_t prefix_len;
  // The node to resume matching at once the prefilter has verified the prefix,
  // or zero where it cannot be skipped. The prefilter compares those bytes
  // already, and walking them again node by node is the whole of the work for a
  // pattern that is a literal: `zeta` over 199 MB matched 2,745,432 times and
  // re-compared four bytes at every one of them.
  uint8_t prefix_skip;
  // Whether a `^` came before the prefix and is stepped over with it, which
  // only holds where the subject's start is the one place it matches: the
  // attempt is then at offset zero or nowhere.
  uint8_t prefix_at_start;
  // Whether a match can only begin where a line does. See `find_line_start`.
  uint8_t line_start;
  // Whether it can only begin where the subject does, so there is one position
  // to try. Decided once rather than per search: it is a walk of the pattern,
  // and a global search asks it once per match.
  uint8_t anchored;
  // Where a global pattern carries on from, in the UTF-16 units node counts.
  // The byte offset beside it is what the matcher actually resumes at: the two
  // are advanced together so neither has to be recomputed from the other, which
  // over a loop of matches would be a scan of the subject per match and turn a
  // walk of the text into a walk of it squared. A program that assigns
  // `lastIndex` itself is the one case that has to convert, and it does.
  int64_t last_index, last_byte;
  Block *blocks;
  uint32_t nblocks, capblocks;
  // The matcher the compiler emitted, when the pattern was known where it was
  // written. `new RegExp("^-\\d")` is as statically known as `/^-\\d/` and
  // gets the same function: what makes it an object rather than a bare pattern
  // is `lastIndex` and being passed around, not how it matches. Null when the
  // pattern really did arrive as a string and had to be parsed.
  void *fn;
  int32_t fn_groups;
  // Each group's name in group order, NUL-separated, or null where the pattern
  // declared none. A compiled pattern is handed the emitter's copy; a parsed
  // one builds its own here.
  char *names;
  size_t names_len;
  // libregexp's bytecode, for a pattern the tree cannot match: lookaround, a
  // backreference, a count over a group, or the `u` and `v` flags. Null for
  // every pattern the tree or an emitted matcher answers.
  uint8_t *bc;
  uint8_t unicode, unicode_sets, has_indices;
  // The same pattern on libregexp, compiled the first time a subject holds a
  // character above the BMP: without `u` that is two UTF-16 units, which the
  // tree, stepping over code points, cannot see.
  uint8_t *astral;
};

typedef int64_t (*TsReFn)(const char *d, int64_t len, int64_t from, int64_t *caps);

// ----------------------------------------------------------------- the parser

typedef struct {
  // The pattern as code points, because a class range is over characters.
  const uint32_t *s;
  uint32_t n, i;
  uint32_t groups;
  uint8_t ignore_case, dot_all;
  TsRegExp *re;
  const char *err;
  // A name per capture group, indexed by group number, or null for a group
  // that has none. Sized by the pattern, which bounds how many groups it can
  // declare, so it never grows.
  char **names;
  uint32_t nnames;
} P;

static void *arena(P *p, size_t bytes) {
  TsRegExp *r = p->re;
  if (r->nblocks == r->capblocks) {
    uint32_t cap = r->capblocks ? r->capblocks * 2 : 16;
    Block *next = tsi_bump_k(cap * sizeof(Block), TS_K_ARRAY_DATA);
    if (r->blocks) {
      memcpy(next, r->blocks, r->nblocks * sizeof(Block));
      tsi_bump_free(r->blocks, r->capblocks * sizeof(Block));
    }
    r->blocks = next;
    r->capblocks = cap;
  }
  void *b = tsi_bump_k(bytes, TS_K_ARRAY_DATA);
  memset(b, 0, bytes);
  r->blocks[r->nblocks].p = b;
  r->blocks[r->nblocks].n = bytes;
  r->nblocks++;
  return b;
}

static void set_done(Set *s) {
  s->map[0] = 0;
  s->map[1] = 0;
  for (uint32_t c = 0; c < 128; c++) {
    int hit = 0;
    for (uint32_t k = 0; k < s->n; k++) {
      if (c >= s->ranges[k].lo && c <= s->ranges[k].hi) {
        hit = 1;
        break;
      }
    }
    if (s->negated ? !hit : hit) s->map[c >> 6] |= (uint64_t)1 << (c & 63);
  }
  // At most two, because past that the searches cost more than the walk.
  s->nstop = 0;
  uint32_t missing = 0;
  for (uint32_t c = 0; c < 128; c++) {
    if (!((s->map[c >> 6] >> (c & 63)) & 1)) {
      missing++;
      if (missing <= 2) s->stop[missing - 1] = (uint8_t)c;
    }
  }
  if (missing >= 1 && missing <= 2) s->nstop = (uint8_t)missing;
  s->ascii = 1;
  if (s->negated) {
    s->ascii = 0;
    return;
  }
  for (uint32_t k = 0; k < s->n; k++) {
    if (s->ranges[k].hi >= 128) {
      s->ascii = 0;
      return;
    }
  }
}

static uint32_t peek(P *p) { return p->i < p->n ? p->s[p->i] : 0xFFFFFFFFu; }

static int eat(P *p, uint32_t c) {
  if (peek(p) == c) {
    p->i++;
    return 1;
  }
  return 0;
}

static int parse_alts(P *p, Alts *out);

// Both cases of every letter the set admits, which is what `i` means for a
// class. Mirrors `Set::fold_case`.
static void fold_case(P *p, Set *s) {
  uint32_t extra = 0;
  for (uint32_t k = 0; k < s->n; k++) {
    if (s->ranges[k].hi - s->ranges[k].lo > 128) continue;
    extra += s->ranges[k].hi - s->ranges[k].lo + 1;
  }
  if (!extra) return;
  Range *out = arena(p, (s->n + extra) * sizeof(Range));
  uint32_t m = 0;
  for (uint32_t k = 0; k < s->n; k++) out[m++] = s->ranges[k];
  for (uint32_t k = 0; k < s->n; k++) {
    if (s->ranges[k].hi - s->ranges[k].lo > 128) continue;
    for (uint32_t c = s->ranges[k].lo; c <= s->ranges[k].hi; c++) {
      uint32_t f = c;
      if (c >= 'a' && c <= 'z') f = c - 'a' + 'A';
      else if (c >= 'A' && c <= 'Z') f = c - 'A' + 'a';
      if (f != c) {
        out[m].lo = f;
        out[m].hi = f;
        m++;
      }
    }
  }
  s->ranges = out;
  s->n = m;
}

static Set set_one(P *p, uint32_t c) {
  Set s;
  s.ranges = arena(p, sizeof(Range));
  s.ranges[0].lo = c;
  s.ranges[0].hi = c;
  s.n = 1;
  s.negated = 0;
  if (p->ignore_case) fold_case(p, &s);
  set_done(&s);
  return s;
}

// The sets `\d`, `\w`, `\s` and their negations stand for.
static int class_escape(P *p, uint32_t e, Set *out) {
  static const Range digit[] = {{'0', '9'}};
  static const Range word[] = {{'0', '9'}, {'A', 'Z'}, {'_', '_'}, {'a', 'z'}};
  static const Range space[] = {{'\t', '\r'},     {' ', ' '},       {0x00A0, 0x00A0},
                                {0x1680, 0x1680}, {0x2000, 0x200A}, {0x2028, 0x2029},
                                {0x202F, 0x202F}, {0x205F, 0x205F}, {0x3000, 0x3000},
                                {0xFEFF, 0xFEFF}};
  const Range *src;
  uint32_t n;
  uint8_t neg = 0;
  switch (e) {
    case 'D': neg = 1; /* fallthrough */
    case 'd': src = digit; n = 1; break;
    case 'W': neg = 1; /* fallthrough */
    case 'w': src = word; n = 4; break;
    case 'S': neg = 1; /* fallthrough */
    case 's': src = space; n = 10; break;
    default: return 0;
  }
  Range *r = arena(p, n * sizeof(Range));
  memcpy(r, src, n * sizeof(Range));
  out->ranges = r;
  out->n = n;
  out->negated = neg;
  set_done(out);
  return 1;
}

static uint32_t hex(P *p, uint32_t count) {
  uint32_t v = 0;
  for (uint32_t k = 0; k < count; k++) {
    uint32_t c = peek(p);
    uint32_t d;
    if (c >= '0' && c <= '9') d = c - '0';
    else if (c >= 'a' && c <= 'f') d = c - 'a' + 10;
    else if (c >= 'A' && c <= 'F') d = c - 'A' + 10;
    else {
      p->err = "this pattern has a bad escape";
      return 0;
    }
    v = v * 16 + d;
    p->i++;
  }
  return v;
}

// One character an escape stands for, where it stands for a character rather
// than a set.
static uint32_t escape_char(P *p, uint32_t e) {
  switch (e) {
    case 'n': return '\n';
    case 'r': return '\r';
    case 't': return '\t';
    case 'f': return '\f';
    case 'v': return '\v';
    case '0': return 0;
    case 'x': return hex(p, 2);
    case 'u':
      if (eat(p, '{')) {
        uint32_t v = 0;
        while (p->i < p->n && peek(p) != '}') {
          uint32_t c = p->s[p->i];
          uint32_t d;
          if (c >= '0' && c <= '9') d = c - '0';
          else if (c >= 'a' && c <= 'f') d = c - 'a' + 10;
          else if (c >= 'A' && c <= 'F') d = c - 'A' + 10;
          else {
            p->err = "this pattern has a bad escape";
            return 0;
          }
          v = v * 16 + d;
          p->i++;
        }
        if (!eat(p, '}')) p->err = "this pattern has a bad escape";
        return v;
      }
      return hex(p, 4);
    default: return e;
  }
}

static int parse_class(P *p, Set *out) {
  uint8_t neg = eat(p, '^') ? 1 : 0;
  // The pattern bounds how many ranges a class can hold, so one block of that
  // size is enough and never grows. A class escape contributes several, which
  // is what the extra room is for.
  Range *r = arena(p, ((size_t)p->n * 10 + 2) * sizeof(Range));
  uint32_t m = 0;
  while (p->i < p->n && peek(p) != ']') {
    uint32_t c = p->s[p->i++];
    if (c == '\\') {
      if (p->i >= p->n) {
        p->err = "this pattern ends in a backslash";
        return 0;
      }
      uint32_t e = p->s[p->i++];
      Set sub;
      if (class_escape(p, e, &sub)) {
        if (sub.negated) {
          p->err = "a negated class escape inside a class is not supported yet";
          return 0;
        }
        for (uint32_t k = 0; k < sub.n; k++) r[m++] = sub.ranges[k];
        continue;
      }
      c = (e == 'b') ? '\b' : escape_char(p, e);
      if (p->err) return 0;
    }
    // `a-z`, but a trailing `-` before `]` is a literal one.
    if (peek(p) == '-' && p->i + 1 < p->n && p->s[p->i + 1] != ']') {
      p->i++;
      uint32_t hi = p->s[p->i++];
      if (hi == '\\') {
        if (p->i >= p->n) {
          p->err = "this pattern ends in a backslash";
          return 0;
        }
        uint32_t e = p->s[p->i++];
        Set sub;
        if (class_escape(p, e, &sub)) {
          p->err = "a range cannot end at a class escape";
          return 0;
        }
        hi = escape_char(p, e);
        if (p->err) return 0;
      }
      if (hi < c) {
        p->err = "a character class range is out of order";
        return 0;
      }
      r[m].lo = c;
      r[m].hi = hi;
      m++;
      continue;
    }
    r[m].lo = c;
    r[m].hi = c;
    m++;
  }
  if (!eat(p, ']')) {
    p->err = "a character class needs a closing bracket";
    return 0;
  }
  out->ranges = r;
  out->n = m;
  out->negated = neg;
  if (p->ignore_case) fold_case(p, out);
  set_done(out);
  return 1;
}

static int number(P *p, uint32_t *out) {
  if (peek(p) < '0' || peek(p) > '9') {
    p->err = "a count needs a number";
    return 0;
  }
  uint32_t v = 0;
  while (peek(p) >= '0' && peek(p) <= '9') {
    v = v * 10 + (p->s[p->i] - '0');
    p->i++;
  }
  *out = v;
  return 1;
}

// Whether a `{` starts a count rather than being a literal brace.
static int braces_ahead(P *p) {
  uint32_t k = p->i + 1;
  if (k >= p->n || p->s[k] < '0' || p->s[k] > '9') return 0;
  while (k < p->n && p->s[k] >= '0' && p->s[k] <= '9') k++;
  if (k < p->n && p->s[k] == ',') {
    k++;
    while (k < p->n && p->s[k] >= '0' && p->s[k] <= '9') k++;
  }
  return k < p->n && p->s[k] == '}';
}

static int parse_atom(P *p, Node *out) {
  uint32_t c = p->s[p->i++];
  switch (c) {
    case '^': out->kind = RE_START; return 1;
    case '$': out->kind = RE_END; return 1;
    case '.': {
      out->kind = RE_CLASS;
      if (p->dot_all) {
        // Everything, which is one range rather than a negated nothing.
        Range *r = arena(p, sizeof(Range));
        r[0].lo = 0;
        r[0].hi = 0x10FFFF;
        out->set.ranges = r;
        out->set.n = 1;
        out->set.negated = 0;
      } else {
        Range *r = arena(p, 3 * sizeof(Range));
        r[0].lo = '\n';
        r[0].hi = '\n';
        r[1].lo = '\r';
        r[1].hi = '\r';
        r[2].lo = 0x2028;
        r[2].hi = 0x2029;
        out->set.ranges = r;
        out->set.n = 3;
        out->set.negated = 1;
      }
      set_done(&out->set);
      return 1;
    }
    case '[': out->kind = RE_CLASS; return parse_class(p, &out->set);
    case '(': {
      out->kind = RE_GROUP;
      if (eat(p, '?')) {
        if (eat(p, ':')) {
          out->index = 0;
        } else if (peek(p) == '=' || peek(p) == '!') {
          p->err = "a lookahead needs a backtracking stack, which this engine does not have";
          return 0;
        } else if (peek(p) == '<' && p->s[p->i + 1] != '=' && p->s[p->i + 1] != '!') {
          // `(?<name>` captures under a name.
          p->i++;
          uint32_t from = p->i;
          while (p->i < p->n && peek(p) != '>') p->i++;
          if (!eat(p, '>') || p->i - 1 == from) {
            p->err = "a named group needs a name and a closing `>`";
            return 0;
          }
          uint32_t len = p->i - 1 - from;
          char *nm = arena(p, (size_t)len + 1);
          for (uint32_t k = 0; k < len; k++) nm[k] = (char)p->s[from + k];
          nm[len] = 0;
          out->index = ++p->groups;
          if (out->index < p->nnames) p->names[out->index] = nm;
          return parse_alts(p, &out->group) && eat(p, ')')
                     ? 1
                     : (p->err = p->err ? p->err : "a group needs a closing parenthesis", 0);
        } else if (peek(p) == '<') {
          p->err = "a lookbehind needs a backtracking stack, which this engine does not have";
          return 0;
        } else {
          p->err = "this group form is not supported";
          return 0;
        }
      } else {
        out->index = ++p->groups;
      }
      if (!parse_alts(p, &out->group)) return 0;
      if (!eat(p, ')')) {
        p->err = "a group needs a closing parenthesis";
        return 0;
      }
      return 1;
    }
    case ')': p->err = "unbalanced `)` in this pattern"; return 0;
    case '*':
    case '+':
    case '?': p->err = "a quantifier has nothing before it to count"; return 0;
    case '\\': {
      if (p->i >= p->n) {
        p->err = "this pattern ends in a backslash";
        return 0;
      }
      uint32_t e = p->s[p->i++];
      if (e >= '1' && e <= '9') {
        p->err = "a backreference needs a backtracking stack, which this engine does not have";
        return 0;
      }
      if (e == 'b' || e == 'B') {
        out->kind = RE_BOUND;
        out->negate = (e == 'B');
        return 1;
      }
      out->kind = RE_CLASS;
      if (class_escape(p, e, &out->set)) {
        if (p->ignore_case && !out->set.negated) {
          fold_case(p, &out->set);
          set_done(&out->set);
        }
        return 1;
      }
      uint32_t ch = escape_char(p, e);
      if (p->err) return 0;
      out->set = set_one(p, ch);
      return 1;
    }
    default: out->kind = RE_CLASS; out->set = set_one(p, c); return 1;
  }
}

static int parse_seq(P *p, Node **out, uint32_t *outn) {
  Node *nodes = arena(p, ((size_t)p->n + 1) * sizeof(Node));
  uint32_t m = 0;
  while (p->i < p->n && peek(p) != '|' && peek(p) != ')') {
    Node *node = &nodes[m];
    if (!parse_atom(p, node)) return 0;
    // A quantifier applies to the atom before it. Over a single character it is
    // a count; over anything else it would need the stack, so it is refused.
    uint32_t min = 0, max = UINT32_MAX;
    int has = 0;
    if (peek(p) == '*') { p->i++; has = 1; }
    else if (peek(p) == '+') { p->i++; min = 1; has = 1; }
    else if (peek(p) == '?') { p->i++; max = 1; has = 1; }
    else if (peek(p) == '{' && braces_ahead(p)) {
      p->i++;
      if (!number(p, &min)) return 0;
      if (eat(p, ',')) {
        if (peek(p) != '}' && !number(p, &max)) return 0;
      } else {
        max = min;
      }
      if (!eat(p, '}')) {
        p->err = "a `{n,m}` count needs a closing brace";
        return 0;
      }
      has = 1;
    }
    if (has) {
      if (node->kind != RE_CLASS) {
        p->err = "a count over a group needs a backtracking stack, which this engine "
                 "does not have; only a single character may be repeated";
        return 0;
      }
      if (max < min) {
        p->err = "a count can never match";
        return 0;
      }
      node->kind = RE_REPEAT;
      node->min = min;
      node->max = max;
      node->greedy = eat(p, '?') ? 0 : 1;
    }
    m++;
  }
  *out = nodes;
  *outn = m;
  return 1;
}

static int parse_alts(P *p, Alts *out) {
  // As with a sequence, the pattern bounds how many branches there can be.
  Node **seq = arena(p, ((size_t)p->n + 1) * sizeof(Node *));
  uint32_t *len = arena(p, ((size_t)p->n + 1) * sizeof(uint32_t));
  uint32_t m = 0;
  for (;;) {
    if (!parse_seq(p, &seq[m], &len[m])) return 0;
    m++;
    if (!eat(p, '|')) break;
  }
  out->seq = seq;
  out->len = len;
  out->n = m;
  return 1;
}

// ---------------------------------------------------------------- the matcher

typedef struct {
  const unsigned char *d;
  int64_t len;
  const TsRegExp *re;
  // Whether every character of the subject is one byte, which is what lets a
  // count walk back by arithmetic instead of remembering where each repetition
  // ended. It is a property of the subject, not of the class: `.` and `[^x]`
  // are negated sets and were taking the remembering path over ASCII text,
  // which allocates once per repeat and is what `quick.*fox` was paying.
  int ascii;
} M;

// One code point at a byte offset and how many bytes it took, from the decoder
// the compiled path uses: the point in the high bits and the width in the low
// three. ASCII is the common case and never reaches it.
static uint32_t cp_at(const M *m, int64_t at, int64_t *width) {
  unsigned char b = m->d[at];
  if (b < 0x80) {
    *width = 1;
    return b;
  }
  int64_t packed = ts_re_cp((const char *)m->d + at, m->len, at);
  *width = packed & 7;
  return (uint32_t)(packed >> 3);
}

// The character ending at `at`, for a word boundary.
static uint32_t cp_before(const M *m, int64_t at) {
  int64_t k = at - 1;
  while (k > 0 && (m->d[k] & 0xC0) == 0x80) k--;
  int64_t w;
  return cp_at(m, k, &w);
}

static int in_set(const Set *s, uint32_t c) {
  if (c < 128) return (int)((s->map[c >> 6] >> (c & 63)) & 1);
  int hit = 0;
  for (uint32_t k = 0; k < s->n; k++) {
    if (c >= s->ranges[k].lo && c <= s->ranges[k].hi) {
      hit = 1;
      break;
    }
  }
  return s->negated ? !hit : hit;
}

static int is_word(uint32_t c) {
  return (c >= '0' && c <= '9') || (c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z') || c == '_';
}

// Whatever follows the node being matched: the rest of this sequence, and then
// whatever the caller had left. Carrying it explicitly is what lets a group and
// a count hand control on without a stack of their own, and it is what makes
// the recursion here bounded by the pattern rather than by the subject.
typedef struct Cont {
  const Node *nodes;
  uint32_t n, k;
  const struct Cont *up;
  // A group to close as control passes out of it, or zero. A group ends where
  // its body finished, which is where whatever follows it began; without a
  // frame to notice that, the only position in hand is the end of the whole
  // match, and `(\\d+)-(\\d+)` reported its first group as the lot.
  uint32_t close;
} Cont;

static int run(const M *m, const Cont *c, int64_t at, int64_t *caps, int64_t *end);


// The positions a count could give back to, walked without remembering them
// where every character it took was one byte.
// The node a continuation has to match next, stepping out of sequences it has
// already finished.
static const Node *cont_first(const Cont *c) {
  while (c && c->k >= c->n) c = c->up;
  return c ? &c->nodes[c->k] : NULL;
}

// The one byte whatever follows a count has to begin with, or -1.
//
// A count gives back one position at a time and the whole matcher runs at each,
// but if what follows begins on a literal then almost none of those positions
// can start it: `quick.*fox` walks back over a sixty character line and only
// the places holding an `f` are worth entering. Testing the byte first turns
// the other fifty-nine into a compare each.
static int cont_lit_byte(const Cont *c) {
  const Node *n = cont_first(c);
  if (!n || n->kind != RE_CLASS || n->set.negated || n->set.n != 1) return -1;
  if (n->set.ranges[0].lo != n->set.ranges[0].hi || n->set.ranges[0].lo >= 128) return -1;
  return (int)n->set.ranges[0].lo;
}

static int repeat_walk(const M *m, const Node *node, const Cont *next, int64_t at, uint32_t took,
                       const int64_t *ends, int64_t *caps, int64_t *end) {
  int64_t lo = node->min, hi = took;
  // Skipping a position this rejects changes no answer: the node after the
  // count is a class admitting exactly this byte, so the matcher would have
  // failed there on its first test.
  int lit = cont_lit_byte(next);
  if (node->greedy) {
    for (int64_t t = hi; t >= lo; t--) {
      int64_t p = ends ? ends[t] : at + t;
      if (lit >= 0 && (p >= m->len || m->d[p] != (unsigned char)lit)) continue;
      if (run(m, next, p, caps, end)) return 1;
    }
  } else {
    for (int64_t t = lo; t <= hi; t++) {
      int64_t p = ends ? ends[t] : at + t;
      if (lit >= 0 && (p >= m->len || m->d[p] != (unsigned char)lit)) continue;
      if (run(m, next, p, caps, end)) return 1;
    }
  }
  return 0;
}

// A node with one way forward, a class, an anchor or a boundary, moves this
// frame on and goes round again; only a count and a group, which have
// positions or branches to come back to, call down. A literal had been a call
// per character, and Hono's `^\/json\/([^/]+)$()` was seven of them deep
// before it reached the part that can backtrack.
static int run(const M *m, const Cont *from, int64_t at, int64_t *caps, int64_t *end) {
  Cont here = *from;
  for (;;) {
    const Cont *c = &here;
    while (c && c->k >= c->n) {
      if (c->close && caps) caps[2 * c->close + 1] = at;
      c = c->up;
    }
    if (!c) {
      *end = at;
      return 1;
    }
    if (c != &here) here = *c;
    const Node *node = &here.nodes[here.k];
    switch (node->kind) {
      case RE_START:
        if (!(at == 0 || (m->re->multiline && m->d[at - 1] == '\n'))) return 0;
        here.k++;
        continue;
      case RE_END:
        if (!(at == m->len || (m->re->multiline && m->d[at] == '\n'))) return 0;
        here.k++;
        continue;
      case RE_BOUND: {
        int before = at > 0 && is_word(cp_before(m, at));
        int64_t w;
        int after = at < m->len && is_word(cp_at(m, at, &w));
        if ((before != after) != !node->negate) return 0;
        here.k++;
        continue;
      }
      case RE_CLASS: {
        if (at >= m->len) return 0;
        int64_t w;
        uint32_t ch = cp_at(m, at, &w);
        if (!in_set(&node->set, ch)) return 0;
        at += w;
        here.k++;
        continue;
      }
      default: break;
    }
    Cont next = {here.nodes, here.n, here.k + 1, here.up, 0};
    switch (node->kind) {
    case RE_REPEAT: {
      // Count how many the class takes from here, up to the ceiling, then walk
      // back. Greedy starts from the longest run and gives back; lazy starts
      // from the shortest and takes more. Neither needs a stack: the count is a
      // number and the walk is a loop.
      //
      // Where the class is all ASCII every repetition was one byte, so the walk
      // back is arithmetic and nothing is remembered. That is the case a hot
      // loop is in, and the one that must not allocate.
      // Where the set admits all but one or two ASCII characters, the run ends
      // at the first of those and `memchr` finds it. Each search is bounded by
      // what the last one found, so looking for a character the subject does
      // not hold cannot scan past the end of the run.
      if (m->ascii && node->set.nstop) {
        int64_t limit = m->len;
        if (node->max != UINT32_MAX) {
          int64_t cap = at + (int64_t)node->max;
          if (cap < limit) limit = cap;
        }
        int64_t stop = limit;
        for (uint8_t k = 0; k < node->set.nstop && stop > at; k++) {
          const void *h = memchr(m->d + at, node->set.stop[k], (size_t)(stop - at));
          if (h) stop = (const unsigned char *)h - m->d;
        }
        uint32_t took = (uint32_t)(stop - at);
        if (took < node->min) return 0;
        return repeat_walk(m, node, &next, at, took, NULL, caps, end);
      }
      if (m->ascii || node->set.ascii) {
        int64_t p = at;
        uint32_t took = 0;
        while (took < node->max && p < m->len && m->d[p] < 0x80
               && ((node->set.map[m->d[p] >> 6] >> (m->d[p] & 63)) & 1)) {
          p++;
          took++;
        }
        if (took < node->min) return 0;
        return repeat_walk(m, node, &next, at, took, NULL, caps, end);
      }
      int64_t small[128];
      int64_t *ends = small;
      int64_t cap = 128;
      int64_t *heap = NULL;
      int64_t p = at;
      uint32_t took = 0;
      ends[0] = p;
      while (took < node->max && p < m->len) {
        int64_t w;
        uint32_t ch = cp_at(m, p, &w);
        if (!in_set(&node->set, ch)) break;
        p += w;
        took++;
        if ((int64_t)took + 1 > cap) {
          int64_t ncap = cap * 2;
          int64_t *grown = tsi_bump_k((size_t)ncap * sizeof(int64_t), TS_K_ARRAY_DATA);
          memcpy(grown, ends, (size_t)cap * sizeof(int64_t));
          if (heap) tsi_bump_free(heap, (size_t)cap * sizeof(int64_t));
          heap = grown;
          ends = grown;
          cap = ncap;
        }
        ends[took] = p;
      }
      int ok = 0;
      if (took >= node->min) ok = repeat_walk(m, node, &next, at, took, ends, caps, end);
      if (heap) tsi_bump_free(heap, (size_t)cap * sizeof(int64_t));
      return ok;
    }
    case RE_GROUP: {
      const Alts *a = &node->group;
      for (uint32_t b = 0; b < a->n; b++) {
        int64_t saved_s = 0, saved_e = 0;
        if (node->index && caps) {
          saved_s = caps[2 * node->index];
          saved_e = caps[2 * node->index + 1];
          caps[2 * node->index] = at;
        }
        // A frame of its own between the branch and what follows, so the
        // position where the body finished is seen as control leaves it.
        Cont closer = {NULL, 0, 0, &next, node->index};
        Cont inner = {a->seq[b], a->len[b], 0, &closer, 0};
        if (run(m, &inner, at, caps, end)) return 1;
        if (node->index && caps) {
          caps[2 * node->index] = saved_s;
          caps[2 * node->index + 1] = saved_e;
        }
      }
      return 0;
    }
    default: return 0;
    }
  }
}

static int match_at(const M *m, int64_t at, int64_t *caps, int64_t *end) {
  const Alts *a = &m->re->alts;
  for (uint32_t b = 0; b < a->n; b++) {
    Cont c = {a->seq[b], a->len[b], 0, NULL, 0};
    if (run(m, &c, at, caps, end)) return 1;
  }
  return 0;
}

// The same, resuming at the node after a prefix the prefilter has already
// compared. `skip` is only ever what `find_prefix` proved can be stepped over.
static int match_verified(const M *m, int64_t at, uint32_t skip, int64_t *caps, int64_t *end) {
  const Alts *a = &m->re->alts;
  Cont c = {a->seq[0], a->len[0], skip + m->re->prefix_at_start, NULL, 0};
  return run(m, &c, at + skip, caps, end);
}

// One attempt per starting position, with the prefilter deciding which
// positions are worth attempting at all.
static int64_t lre_search(const uint8_t *bc, const unsigned char *d, int64_t len, int64_t from,
                          int ascii, int64_t *caps, int64_t *end);

static uint8_t *lre_build(const char *src, int64_t n, int flags, char *err, int err_len);
static int lre_flags_of(const char *flags, int64_t n, int *bad);

static int has_astral(const unsigned char *d, int64_t len) {
  for (int64_t k = 0; k < len; k++) {
    if (d[k] >= 0xF0) return 1;
  }
  return 0;
}

static int64_t search_from(const TsRegExp *r, const unsigned char *d, int64_t len, int64_t from,
                           int ascii, int64_t *caps, int64_t *end) {
  if (r->bc) return lre_search(r->bc, d, len, from, ascii, caps, end);
  if (!ascii && has_astral(d, len)) {
    TsRegExp *w = (TsRegExp *)(uintptr_t)r;
    if (!w->astral) {
      int bad = 0;
      char err[128];
      w->astral = lre_build(ts_str_flatten(r->source), ts_str_bytes(r->source),
                            lre_flags_of(ts_str_flatten(r->flags_text), ts_str_bytes(r->flags_text), &bad), err,
                            sizeof err);
      if (!w->astral) trap("a pattern the tree matches would not compile on libregexp");
    }
    return lre_search(w->astral, d, len, from, 0, caps, end);
  }
  M m = {d, len, r, ascii};
  int anchored = r->anchored;
  int64_t at = from;
  while (at <= len) {
    int verified = 0;
    if (r->prefix_len && !r->line_start) {
      verified = 1;
      // Nothing can begin a match with less than the literal left.
      if (at + r->prefix_len > len) return -1;
      if (memcmp(d + at, r->prefix, r->prefix_len) != 0) {
        if (anchored) return -1;
        // The same two ways the compiled path uses, and for the same reason:
        // the search is worth a call over a long subject and is not over a
        // short one.
        if (len - at > 32) {
          int64_t hit = tsi_find_sub((const char *)d, len, r->prefix, r->prefix_len, at);
          if (hit < 0) return -1;
          at = hit;
        } else {
          at++;
          continue;
        }
      }
    }
    if (verified && r->prefix_skip) {
      if (r->prefix_at_start && at != 0) return -1;
      if (match_verified(&m, at, r->prefix_skip, caps, end)) return at;
    } else if (match_at(&m, at, caps, end)) {
      return at;
    }
    if (anchored || at >= len) return -1;
    if (r->line_start) {
      // The next position a line begins at, found rather than walked to.
      const void *nl = memchr(d + at, '\n', (size_t)(len - at));
      if (!nl) return -1;
      at = (const unsigned char *)nl - d + 1;
      continue;
    }
    int64_t w;
    (void)cp_at(&m, at, &w);
    at += w;
  }
  return -1;
}

// ------------------------------------------------------------- libregexp

// What libregexp asks of its host. The interpreter keeps its backtracking
// stack on the heap past a small static one, so the C stack only grows with
// the pattern's nesting while compiling, and a pattern is bounded by its text.
bool lre_check_stack_overflow(void *opaque, size_t alloca_size) {
  (void)opaque;
  (void)alloca_size;
  return false;
}

int lre_check_timeout(void *opaque) {
  (void)opaque;
  return 0;
}

void *lre_realloc(void *opaque, void *ptr, size_t size) {
  (void)opaque;
  if (size == 0) {
    free(ptr);
    return NULL;
  }
  return realloc(ptr, size);
}

static int lre_flags_of(const char *flags, int64_t n, int *bad) {
  int f = 0;
  for (int64_t k = 0; k < n; k++) {
    switch (flags[k]) {
      case 'g': f |= LRE_FLAG_GLOBAL; break;
      case 'i': f |= LRE_FLAG_IGNORECASE; break;
      case 'm': f |= LRE_FLAG_MULTILINE; break;
      case 's': f |= LRE_FLAG_DOTALL; break;
      case 'u': f |= LRE_FLAG_UNICODE; break;
      case 'v': f |= LRE_FLAG_UNICODE_SETS; break;
      case 'y': f |= LRE_FLAG_STICKY; break;
      case 'd': f |= LRE_FLAG_INDICES; break;
      default: *bad = 1; break;
    }
  }
  return f;
}

static int all_ascii(const unsigned char *d, int64_t len) {
  int64_t k = 0;
  for (; k + 8 <= len; k += 8) {
    uint64_t w;
    memcpy(&w, d + k, 8);
    if (w & 0x8080808080808080ull) return 0;
  }
  for (; k < len; k++) {
    if (d[k] & 0x80) return 0;
  }
  return 1;
}

// One match at or after `from`, every offset in bytes as the rest of the
// runtime counts them.
//
// libregexp reads Latin-1 or UTF-16, and a string here is UTF-8. ASCII is the
// same bytes in either, so an ASCII subject is handed over as it is. Anything
// else is widened to UTF-16 for the attempt, with a table back from each unit
// to the byte it began at; a lone surrogate is three bytes here and one unit
// there, which the table carries like any other character.
static int64_t lre_search(const uint8_t *bc, const unsigned char *d, int64_t len, int64_t from,
                          int ascii, int64_t *caps, int64_t *end) {
  if (from > len) return -1;
  int ncap = lre_get_capture_count(bc);
  int alloc = lre_get_alloc_count(bc);
  uint8_t *stack_caps[64];
  uint8_t **cap = alloc <= 64 ? stack_caps : malloc(sizeof(uint8_t *) * (size_t)alloc);
  int64_t at = -1;
  if (ascii || all_ascii(d, len)) {
    int rc = lre_exec(cap, bc, d, (int)from, (int)len, 0, NULL);
    if (rc == 1) {
      at = cap[0] - d;
      *end = cap[1] - d;
      if (caps) {
        for (int k = 0; k < ncap; k++) {
          caps[2 * k] = cap[2 * k] ? cap[2 * k] - d : -1;
          caps[2 * k + 1] = cap[2 * k + 1] ? cap[2 * k + 1] - d : -1;
        }
      }
    } else if (rc < 0) {
      if (cap != stack_caps) free(cap);
      tsi_throw_named("RangeError", "Maximum call stack size exceeded");
    }
  } else {
    uint16_t *u = malloc(sizeof(uint16_t) * (size_t)(len + 1));
    int64_t *byte = malloc(sizeof(int64_t) * (size_t)(len + 2));
    int64_t n = 0, start = -1;
    for (int64_t k = 0; k < len;) {
      if (k == from) start = n;
      unsigned c = d[k];
      int64_t w = c < 0x80 ? 1 : c < 0xE0 ? 2 : c < 0xF0 ? 3 : 4;
      if (k + w > len) w = len - k;
      uint32_t cp = c;
      if (w == 2) cp = ((c & 0x1Fu) << 6) | (d[k + 1] & 0x3Fu);
      else if (w == 3) cp = ((c & 0x0Fu) << 12) | ((uint32_t)(d[k + 1] & 0x3Fu) << 6) | (d[k + 2] & 0x3Fu);
      else if (w == 4)
        cp = ((c & 0x07u) << 18) | ((uint32_t)(d[k + 1] & 0x3Fu) << 12) | ((uint32_t)(d[k + 2] & 0x3Fu) << 6)
             | (d[k + 3] & 0x3Fu);
      if (cp >= 0x10000) {
        cp -= 0x10000;
        byte[n] = k;
        u[n++] = (uint16_t)(0xD800 + (cp >> 10));
        byte[n] = k + w;
        u[n++] = (uint16_t)(0xDC00 + (cp & 0x3FF));
      } else {
        byte[n] = k;
        u[n++] = (uint16_t)cp;
      }
      k += w;
    }
    byte[n] = len;
    if (start < 0) start = n;
    int rc = lre_exec(cap, bc, (const uint8_t *)u, (int)start, (int)n, 1, NULL);
    if (rc == 1) {
      const uint8_t *base = (const uint8_t *)u;
      at = byte[(cap[0] - base) / 2];
      *end = byte[(cap[1] - base) / 2];
      if (caps) {
        for (int k = 0; k < ncap; k++) {
          caps[2 * k] = cap[2 * k] ? byte[(cap[2 * k] - base) / 2] : -1;
          caps[2 * k + 1] = cap[2 * k + 1] ? byte[(cap[2 * k + 1] - base) / 2] : -1;
        }
      }
    }
    free(u);
    free(byte);
    if (rc < 0) {
      if (cap != stack_caps) free(cap);
      tsi_throw_named("RangeError", "Maximum call stack size exceeded");
    }
  }
  if (cap != stack_caps) free(cap);
  return at;
}

// libregexp reads the pattern up to a terminator as well as up to its length,
// and neither a string here nor the emitter's constant carries one. Without
// `u` or `v` it reads units rather than code points, so a character above the
// BMP is handed over as its two surrogates, each in three bytes, as QuickJS
// hands it its own strings.
static uint8_t *lre_build(const char *src, int64_t n, int flags, char *err, int err_len) {
  int units = !(flags & (LRE_FLAG_UNICODE | LRE_FLAG_UNICODE_SETS));
  char *text = malloc((size_t)n * 2 + 1);
  size_t m = 0;
  for (int64_t k = 0; k < n;) {
    unsigned char c = (unsigned char)src[k];
    if (units && c >= 0xF0 && k + 4 <= n) {
      uint32_t cp = ((c & 0x07u) << 18) | ((uint32_t)(src[k + 1] & 0x3F) << 12)
                    | ((uint32_t)(src[k + 2] & 0x3F) << 6) | (uint32_t)(src[k + 3] & 0x3F);
      cp -= 0x10000;
      uint32_t half[2] = {0xD800 + (cp >> 10), 0xDC00 + (cp & 0x3FF)};
      for (int h = 0; h < 2; h++) {
        text[m++] = (char)(0xE0 | (half[h] >> 12));
        text[m++] = (char)(0x80 | ((half[h] >> 6) & 0x3F));
        text[m++] = (char)(0x80 | (half[h] & 0x3F));
      }
      k += 4;
    } else {
      text[m++] = (char)c;
      k++;
    }
  }
  text[m] = 0;
  int bc_len;
  uint8_t *bc = lre_compile(&bc_len, err, err_len, text, m, flags, NULL);
  free(text);
  return bc;
}

// The matcher the compiler emits for a pattern written down that the emitted
// code cannot match: the bytecode is compiled the first time the pattern is
// used and kept in the global the emitter gave it, so a pattern in a loop is
// compiled once. Two threads reaching it at once each compile one, and the
// one that loses the exchange frees its own.
int64_t ts_re_lre_find(void *cache, const char *src, int64_t src_len, const char *flags, int64_t flags_len,
                       const char *d, int64_t len, int64_t from, int64_t *caps) {
  _Atomic(uint8_t *) *slot = cache;
  uint8_t *bc = atomic_load_explicit(slot, memory_order_acquire);
  if (!bc) {
    int bad = 0;
    char err[128];
    uint8_t *mine = lre_build(src, src_len, lre_flags_of(flags, flags_len, &bad), err, sizeof err);
    if (!mine) {
      fprintf(stderr, "ferrits: /%.*s/%.*s: %s\n", (int)src_len, src, (int)flags_len, flags, err);
      trap("a pattern the compiler checked would not compile");
    }
    uint8_t *none = NULL;
    if (atomic_compare_exchange_strong_explicit(slot, &none, mine, memory_order_acq_rel, memory_order_acquire)) {
      bc = mine;
    } else {
      free(mine);
      bc = none;
    }
  }
  int64_t end = 0;
  return lre_search(bc, (const unsigned char *)d, len, from, 0, caps, &end);
}

// The literal every match has to begin with, as far as it goes.
//
// Mirrors `first_byte` in `crates/ferrits/src/regex/emit.rs` and extends it: `^`, `$` and `\b`
// take no characters, so the literal is behind them, and a run of
// single-character classes is a literal of that length rather than of one.
// Alternatives have to agree, and only on what they share.
//
// Conservative on purpose: a negated class, a class of more than one character,
// anything above ASCII and anything quantified all end the run, and a pattern
// with no leading literal at all is searched exactly as it was.
static void find_prefix(TsRegExp *r) {
    r->prefix_len = 0;
    r->prefix_skip = 0;
    r->prefix_at_start = 0;
    int leading = 1;
    int at_start = 0;
    for (uint32_t b = 0; b < r->alts.n; b++) {
        char buf[TS_RE_PREFIX_MAX];
        uint32_t m = 0;
        uint32_t k = 0;
        while (k < r->alts.len[b]) {
            uint8_t kind = r->alts.seq[b][k].kind;
            if (kind != RE_START && kind != RE_END && kind != RE_BOUND) break;
            k++;
        }
        // Something zero-width came first, so the literal does not start where
        // the match does and its nodes cannot simply be stepped over, unless
        // it is a lone `^` outside multiline, which holds at offset zero only.
        if (k == 1 && r->alts.seq[b][0].kind == RE_START && !r->multiline) at_start = 1;
        else if (k != 0) leading = 0;
        for (; k < r->alts.len[b] && m < TS_RE_PREFIX_MAX; k++) {
            const Node *n = &r->alts.seq[b][k];
            if (n->kind != RE_CLASS || n->set.negated || n->set.n != 1) break;
            if (n->set.ranges[0].lo != n->set.ranges[0].hi || n->set.ranges[0].lo >= 128) break;
            buf[m++] = (char)n->set.ranges[0].lo;
        }
        if (m == 0) {
            r->prefix_len = 0;
            return;
        }
        if (b == 0) {
            memcpy(r->prefix, buf, m);
            r->prefix_len = (uint8_t)m;
            continue;
        }
        uint32_t common = 0;
        while (common < r->prefix_len && common < m && r->prefix[common] == buf[common]) common++;
        if (common == 0) {
            r->prefix_len = 0;
            return;
        }
        r->prefix_len = (uint8_t)common;
    }
    // Only one alternative can be skipped into: with several, the same bytes
    // sit at different nodes and there is no single place to resume.
    if (leading && r->alts.n == 1) {
      r->prefix_skip = r->prefix_len;
      r->prefix_at_start = (uint8_t)at_start;
    }
}

// Whether every alternative begins at the start of a line, which under `m` is
// the position after a newline. Those are the only positions worth attempting,
// and there is one per line rather than one per character: `/^the/` over a
// twenty-six megabyte corpus is four hundred thousand of them against
// twenty-six million.
static void find_anchored(TsRegExp *r) {
  // Sticky says the same thing about wherever the cursor is that `^` says
  // about position zero: one position to try, and nothing to walk forward to.
  if (r->sticky) {
    r->anchored = 1;
    return;
  }
  r->anchored = 0;
  if (r->multiline) return;
  for (uint32_t b = 0; b < r->alts.n; b++) {
    if (r->alts.len[b] == 0 || r->alts.seq[b][0].kind != RE_START) return;
  }
  r->anchored = 1;
}

static void find_line_start(TsRegExp *r) {
  r->line_start = 0;
  if (!r->multiline) return;
  for (uint32_t b = 0; b < r->alts.n; b++) {
    if (r->alts.len[b] == 0 || r->alts.seq[b][0].kind != RE_START) return;
  }
  r->line_start = 1;
}

// ----------------------------------------------------------------- the object

// Why the last `ts_regexp_new` answered NULL. Read once, immediately, by the
// thunk that turns it into the thrown `SyntaxError`.
static _Thread_local const char *g_regexp_err;
static const char BAD_FLAG[] = "that is not a regular expression flag";

const char *tsi_regexp_error(void) {
  return g_regexp_err ? g_regexp_err : "this pattern is not supported";
}

// `source` as the standard writes it back: text that reads as the same
// pattern between two slashes. A `/` outside a class is escaped, a line
// terminator is spelled as its escape, and no text at all is `(?:)`, which is
// what a pattern built from a string needs and a literal already is.
static TsString *escaped_source(TsString *source) {
  const char *d = ts_str_flatten(source);
  size_t n = (size_t)source->len;
  if (n == 0) return ts_str_new_lit("(?:)");
  int needs = 0;
  for (size_t i = 0; i < n && !needs; i++) {
    unsigned char c = (unsigned char)d[i];
    needs = c == '/' || c == '\n' || c == '\r' || (c == 0xE2 && i + 2 < n && (unsigned char)d[i + 1] == 0x80
                                                    && ((unsigned char)d[i + 2] == 0xA8 || (unsigned char)d[i + 2] == 0xA9));
  }
  if (!needs) {
    ts_str_dup(source);
    return source;
  }
  TsBuf b = {NULL, 0, 0};
  int in_class = 0;
  for (size_t i = 0; i < n; i++) {
    char c = d[i];
    if (c == '\\' && i + 1 < n && d[i + 1] != '\n' && d[i + 1] != '\r') {
      tsi_buf_put(&b, d + i, 2);
      i++;
      continue;
    }
    if (c == '\n') { tsi_buf_put(&b, "\\n", 2); continue; }
    if (c == '\r') { tsi_buf_put(&b, "\\r", 2); continue; }
    if ((unsigned char)c == 0xE2 && i + 2 < n && (unsigned char)d[i + 1] == 0x80
        && ((unsigned char)d[i + 2] == 0xA8 || (unsigned char)d[i + 2] == 0xA9)) {
      tsi_buf_put(&b, (unsigned char)d[i + 2] == 0xA8 ? "\\u2028" : "\\u2029", 6);
      i += 2;
      continue;
    }
    if (c == '[') in_class = 1;
    else if (c == ']') in_class = 0;
    else if (c == '/' && !in_class) {
      tsi_buf_put(&b, "\\/", 2);
      continue;
    }
    tsi_buf_put(&b, &c, 1);
  }
  size_t len = b.len;
  char *bytes = tsi_bump_k(len + 1, TS_K_STR_DATA);
  memcpy(bytes, b.data, len);
  bytes[len] = 0;
  free(b.data);
  int64_t u16 = tsi_utf8_measure(bytes, len);
  return tsi_str_known(bytes, (int64_t)len, u16 < 0 ? (int64_t)len : u16);
}

// The flags as a program reads them back: alphabetical, whatever order they
// were written in. `new RegExp("a", "mig").flags` is "gim" in node, so keeping
// the string the caller passed would answer differently for the same pattern.
static TsString *canon_flags(TsRegExp *r) {
  char buf[9];
  int n = 0;
  if (r->has_indices) buf[n++] = 'd';
  if (r->global) buf[n++] = 'g';
  if (r->ignore_case) buf[n++] = 'i';
  if (r->multiline) buf[n++] = 'm';
  if (r->dot_all) buf[n++] = 's';
  if (r->unicode) buf[n++] = 'u';
  if (r->unicode_sets) buf[n++] = 'v';
  if (r->sticky) buf[n++] = 'y';
  buf[n] = 0;
  char *out = tsi_bump_k((size_t)n + 1, TS_K_STR_DATA);
  memcpy(out, buf, (size_t)n + 1);
  return tsi_str_known(out, n, n);
}

// The same object, over a matcher the compiler already wrote.
//
// Only the flags are read here: the pattern was parsed where it was written,
// and refused there if it could not be, so there is nothing left to reject and
// nothing to allocate for a tree.
TsRegExp *ts_regexp_new_compiled(TsString *source, TsString *flags, void *fn, int32_t groups,
                                 TsString *names) {
  g_regexp_err = NULL;
  TsRegExp *r = tsi_bump_k(sizeof(TsRegExp), TS_K_OBJECT);
  memset(r, 0, sizeof(TsRegExp));
  r->rc = 1;
  r->kind = TS_OBJ_REGEXP;
  r->fn = fn;
  r->fn_groups = groups;
  // The emitter's copy, which outlives every object built over it, so it is
  // pointed at rather than copied and is not freed with the object.
  r->names = names ? (char *)(uintptr_t)(const void *)ts_str_flatten(names) : NULL;
  r->names_len = 0;
  const char *fd = ts_str_flatten(flags);
  int64_t fn_len = ts_str_bytes(flags);
  for (int64_t k = 0; k < fn_len; k++) {
    switch (fd[k]) {
      case 'd': r->has_indices = 1; break;
      case 'g': r->global = 1; break;
      case 'i': r->ignore_case = 1; break;
      case 'm': r->multiline = 1; break;
      case 's': r->dot_all = 1; break;
      case 'u': r->unicode = 1; break;
      case 'v': r->unicode_sets = 1; break;
      case 'y': r->sticky = 1; break;
      default: break;
    }
  }
  r->source = escaped_source(source);
  r->flags_text = canon_flags(r);
  return r;
}

static _Thread_local char g_lre_err[160];

// The pattern on libregexp, for what the tree does not match. Its own message
// where it refuses, since it is the engine that read the whole pattern.
static TsRegExp *lre_try(TsString *source, TsString *flags) {
  const char *fd = ts_str_flatten(flags);
  int64_t fl = ts_str_bytes(flags);
  int bad = 0;
  int f = lre_flags_of(fd, fl, &bad);
  if (bad) {
    g_regexp_err = BAD_FLAG;
    return NULL;
  }
  char err[128];
  uint8_t *bc = lre_build(ts_str_flatten(source), ts_str_bytes(source), f, err, sizeof err);
  if (!bc) {
    snprintf(g_lre_err, sizeof g_lre_err, "%s", err);
    g_regexp_err = g_lre_err;
    return NULL;
  }
  TsRegExp *r = tsi_bump_k(sizeof(TsRegExp), TS_K_OBJECT);
  memset(r, 0, sizeof(TsRegExp));
  r->rc = 1;
  r->kind = TS_OBJ_REGEXP;
  r->bc = bc;
  r->global = (f & LRE_FLAG_GLOBAL) != 0;
  r->ignore_case = (f & LRE_FLAG_IGNORECASE) != 0;
  r->multiline = (f & LRE_FLAG_MULTILINE) != 0;
  r->dot_all = (f & LRE_FLAG_DOTALL) != 0;
  r->unicode = (f & LRE_FLAG_UNICODE) != 0;
  r->unicode_sets = (f & LRE_FLAG_UNICODE_SETS) != 0;
  r->has_indices = (f & LRE_FLAG_INDICES) != 0;
  r->sticky = (f & LRE_FLAG_STICKY) != 0;
  r->groups = (uint32_t)(lre_get_capture_count(bc) - 1);
  if (r->groups > 64) {
    free(bc);
    tsi_bump_free(r, sizeof(TsRegExp));
    g_regexp_err = "a pattern with more than 64 capture groups is not supported";
    return NULL;
  }
  const char *names = lre_get_groupnames(bc);
  if (names) {
    size_t want = 1;
    const char *q = names;
    for (uint32_t k = 1; k <= r->groups; k++) {
      size_t l = strlen(q);
      want += l + 1;
      q += l + LRE_GROUP_NAME_TRAILER_LEN;
    }
    r->names = tsi_bump_k(want, TS_K_MISC);
    r->names_len = want;
    r->names[0] = 0;
    size_t at = 1;
    q = names;
    for (uint32_t k = 1; k <= r->groups; k++) {
      size_t l = strlen(q);
      memcpy(r->names + at, q, l + 1);
      at += l + 1;
      q += l + LRE_GROUP_NAME_TRAILER_LEN;
    }
  }
  r->source = escaped_source(source);
  r->flags_text = canon_flags(r);
  return r;
}

// A pattern that arrived as a string and is not one this can match.
//
// Where the pattern is written down this is a compile error naming the
// construct; here there is nothing to refuse until it arrives, so it is the
// same sentence thrown. Returning nothing instead left the caller with a null
// object and the next call to it a segmentation fault.
//
// A `SyntaxError`, as node's is, so a `catch` that tests for one takes it, and
// the flags are written after the pattern as node writes them.
[[noreturn]] static void throw_syntax(char *msg, size_t n) {
  if (!tsi_error_size) tsi_throw_message(msg);
  void *e = tsi_error_named("SyntaxError", msg);
  tsi_bump_free(msg, n);
  ts_throw(e, tsi_error_ops);
}

[[noreturn]] static void tsi_throw_bad_pattern(TsString *source, TsString *flags, const char *why) {
  const char *fd = flags ? ts_str_flatten(flags) : "";
  if (why == BAD_FLAG) {
    size_t n = strlen(fd) + 64;
    char *msg = tsi_bump_k(n, TS_K_MISC);
    snprintf(msg, n, "Invalid flags supplied to RegExp constructor '%s'", fd);
    throw_syntax(msg, n);
  }
  const char *src = source ? ts_str_flatten(source) : "";
  char canon[16];
  int k = 0;
  for (const char *order = "dgimsuvy"; *order && k < 15; order++)
    if (strchr(fd, *order)) canon[k++] = *order;
  canon[k] = 0;
  size_t n = strlen(src) + strlen(why) + 64;
  char *msg = tsi_bump_k(n, TS_K_MISC);
  snprintf(msg, n, "Invalid regular expression: /%s/%s: %s", src, canon, why);
  throw_syntax(msg, n);
}

// The same, answering NULL and leaving the reason in `tsi_regexp_error`
// instead of throwing. `ts_regexp_new` is the one a program reaches, and it
// throws; this is what the runtime's own tests use, having no frame to unwind
// to, and what keeps them able to check that a pattern is refused at all.
TsRegExp *tsi_regexp_try(TsString *source, TsString *flags) {
  g_regexp_err = NULL;
  TsRegExp *r = tsi_bump_k(sizeof(TsRegExp), TS_K_OBJECT);
  memset(r, 0, sizeof(TsRegExp));
  r->rc = 1;
  r->kind = TS_OBJ_REGEXP;

  const char *fd = ts_str_flatten(flags);
  int64_t fn = ts_str_bytes(flags);
  for (int64_t k = 0; k < fn && !g_regexp_err; k++) {
    // A flag written twice, or `u` beside `v`, is no set of flags at all.
    if (memchr(fd, fd[k], (size_t)k) || (fd[k] == 'u' && memchr(fd, 'v', (size_t)fn))) {
      g_regexp_err = BAD_FLAG;
      break;
    }
    switch (fd[k]) {
      case 'd': r->has_indices = 1; break;
      case 'g': r->global = 1; break;
      case 'i': r->ignore_case = 1; break;
      case 'm': r->multiline = 1; break;
      case 's': r->dot_all = 1; break;
      case 'y': r->sticky = 1; break;
      case 'u':
      case 'v': r->unicode = 1; break;
      default: g_regexp_err = BAD_FLAG; break;
    }
  }
  if (g_regexp_err || r->unicode) {
    tsi_bump_free(r, sizeof(TsRegExp));
    return g_regexp_err ? NULL : lre_try(source, flags);
  }

  // The pattern as code points, so a class range is over characters.
  const char *sd = ts_str_flatten(source);
  int64_t sn = ts_str_bytes(source);
  size_t cps_bytes = (size_t)(sn + 1) * sizeof(uint32_t);
  uint32_t *cps = tsi_bump_k(cps_bytes, TS_K_ARRAY_DATA);
  uint32_t cn = 0;
  M dec = {(const unsigned char *)sd, sn, r, 0};
  for (int64_t k = 0; k < sn;) {
    int64_t w;
    cps[cn++] = cp_at(&dec, k, &w);
    k += w;
  }

  P p = {cps, cn, 0, 0, r->ignore_case, r->dot_all, r, NULL, NULL, cn + 2};
  p.names = tsi_bump_k((size_t)p.nnames * sizeof(char *), TS_K_MISC);
  memset(p.names, 0, (size_t)p.nnames * sizeof(char *));
  int ok = parse_alts(&p, &r->alts);
  if (ok && p.i < p.n) {
    p.err = "unbalanced `)` in this pattern";
    ok = 0;
  }
  tsi_bump_free(cps, cps_bytes);
  if (!ok) {
    tsi_bump_free(p.names, (size_t)p.nnames * sizeof(char *));
    ts_regexp_drop(r);
    return lre_try(source, flags);
  }
  r->groups = p.groups;
  if (r->groups > 64) {
    tsi_bump_free(p.names, (size_t)p.nnames * sizeof(char *));
    ts_regexp_drop(r);
    g_regexp_err = "a pattern with more than 64 capture groups is not supported";
    return NULL;
  }
  int any_name = 0;
  for (uint32_t k = 0; k <= p.groups && k < p.nnames; k++) {
    if (p.names[k]) any_name = 1;
  }
  if (any_name) {
    size_t want = 0;
    for (uint32_t k = 0; k <= p.groups; k++) want += strlen(p.names[k] ? p.names[k] : "") + 1;
    r->names = tsi_bump_k(want, TS_K_MISC);
    r->names_len = want;
    size_t at = 0;
    for (uint32_t k = 0; k <= p.groups; k++) {
      const char *n = p.names[k] ? p.names[k] : "";
      size_t l = strlen(n);
      memcpy(r->names + at, n, l + 1);
      at += l + 1;
    }
  }
  // Read out above, so it goes back only now.
  tsi_bump_free(p.names, (size_t)p.nnames * sizeof(char *));
  find_prefix(r);
  find_line_start(r);
  find_anchored(r);
  r->source = escaped_source(source);
  r->flags_text = canon_flags(r);
  return r;
}

TsRegExp *ts_regexp_new(TsString *source, TsString *flags) {
  TsRegExp *r = tsi_regexp_try(source, flags);
  if (!r) tsi_throw_bad_pattern(source, flags, tsi_regexp_error());
  return r;
}

// A second object over the same pattern, which is what a structured clone of
// one is: node copies the source and the flags and starts `lastIndex` over, so
// the two search independently.
//
// Two ways, because the compiled half owns nothing. A pattern the compiler
// wrote a matcher for has an empty tree, no blocks and a `names` the emitter
// owns, so copying the struct and taking a reference on the two strings is the
// whole of it. One that arrived as a string carries a parse tree in a bump
// arena, and re-parsing is cheaper than a deep copy of it and is what keeps
// this from having a second owner of every block.
//
// The re-parse cannot fail: these are the bytes that parsed when the object
// was made. It is an invariant rather than a case, so it traps rather than
// throwing, which is also what keeps the clone walk `nounwind`.
TsRegExp *tsi_regexp_clone(TsRegExp *r, int32_t share) {
  if (!r) return NULL;
  TsRegExp *d;
  if (!r->fn) {
    d = tsi_regexp_try(r->source, r->flags_text);
    if (!d) trap("a RegExp that parsed once would not parse again");
  } else {
    d = tsi_bump_k(sizeof(TsRegExp), TS_K_OBJECT);
    memcpy(d, r, sizeof *d);
    d->rc = 1;
    d->last_index = 0;
    d->last_byte = 0;
    ts_str_dup(d->source);
    ts_str_dup(d->flags_text);
  }
  // Both halves are the sender's strings, now held by the receiver too. A
  // string that crosses on its own is marked shared by `ts_clone_str`; one
  // that crosses inside a `RegExp` has to be marked here, or the sender's
  // drop is a plain decrement beside the receiver's atomic read, which
  // `tsan` reports and which loses an update.
  if (share) {
    ts_share_str(d->source);
    ts_share_str(d->flags_text);
  }
  return d;
}

void ts_regexp_dup(TsRegExp *r) {
  if (!r || r->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (r->rc < 0) rc_fail("dup of a RegExp whose count is already negative", r);
  if (r->kind != TS_OBJ_REGEXP)
    rc_fail("dup of a RegExp with a corrupt kind, probably already freed", r);
#endif
  r->rc++;
}

void ts_regexp_drop(TsRegExp *r) {
  if (!r || r->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (r->rc < 0) rc_fail("drop of a RegExp whose count is already negative", r);
  if (r->kind != TS_OBJ_REGEXP)
    rc_fail("drop of a RegExp with a corrupt kind, probably already freed", r);
#endif
  if (--r->rc != 0) return;
  if (r->source) ts_str_drop(r->source);
  if (r->flags_text) ts_str_drop(r->flags_text);
  for (uint32_t k = 0; k < r->nblocks; k++) tsi_bump_free(r->blocks[k].p, r->blocks[k].n);
  // Zero length means the emitter owns them.
  if (r->names && r->names_len) tsi_bump_free(r->names, r->names_len);
  if (r->blocks) tsi_bump_free(r->blocks, r->capblocks * sizeof(Block));
  free(r->bc);
  free(r->astral);
  tsi_bump_free(r, sizeof(TsRegExp));
}

static void tsi_regexp_seek(TsRegExp *r, const char *d, int64_t n, int ascii);

// `test`, which for a global pattern is where it left off and moves the cursor.
//
// That is node's behaviour and it is what lets a program find every match in
// one pass over the subject rather than cutting the subject into pieces first.
// A failed match resets the cursor, exactly as the specification says.
int32_t ts_regexp_test(TsRegExp *r, TsString *subject) {
  const char *d = ts_str_flatten(subject);
  int64_t n = ts_str_bytes(subject);
  int64_t caps[2 + 2 * 64];
  // A sticky pattern keeps a cursor for the same reason a global one does, and
  // the difference between them is where it may match rather than whether it
  // remembers: `g` searches forward from `lastIndex` and `y` only tries it.
  if (!r->global && !r->sticky) {
    if (r->fn) return ((TsReFn)r->fn)(d, n, 0, caps) >= 0;
    int64_t end;
    return search_from(r, (const unsigned char *)d, n, 0, subject->u16len == subject->len, NULL, &end) >= 0;
  }
  if (r->last_byte < 0) tsi_regexp_seek(r, d, n, subject->u16len == subject->len);
  if (r->last_byte > n) {
    r->last_index = 0;
    r->last_byte = 0;
    return 0;
  }
  int64_t end;
  int64_t at;
  if (r->fn) {
    at = ((TsReFn)r->fn)(d, n, r->last_byte, caps);
    end = at < 0 ? 0 : caps[1];
  } else {
    at = search_from(r, (const unsigned char *)d, n, r->last_byte,
                     subject->u16len == subject->len, NULL, &end);
  }
  if (at < 0) {
    r->last_index = 0;
    r->last_byte = 0;
    return 0;
  }
  // An empty match would leave the cursor where it was and the loop around this
  // would never end, so it moves on by one character.
  int64_t next = end > at ? end : at + 1;
  // An all-ASCII subject counts one UTF-16 unit per byte, so the cursor is the
  // byte offset and there is nothing to measure. Measuring anyway walked the
  // span between one match and the next, which over a subject with many matches
  // is the whole text again in small pieces: `/z/` over a 26 MB corpus with
  // 686,130 matches spent 15 of its 16 ms there, and the same scan for a
  // pattern with 804 matches spent one.
  if (subject->u16len == subject->len) {
    r->last_index = next;
  } else {
    r->last_index += tsi_utf8_measure(d + r->last_byte, (size_t)(next - r->last_byte));
  }
  r->last_byte = next;
  return 1;
}

int64_t ts_regexp_last_index(TsRegExp *r) { return r->last_index; }

// Assigning it is the one case that cannot be incremental, because the program
// may have jumped anywhere. Only a global pattern keeps a cursor at all.
void ts_regexp_set_last_index(TsRegExp *r, double v) {
  int64_t want = (int64_t)v;
  if (want < 0) want = 0;
  r->last_index = want;
  // Which byte that is depends on the subject, which is not known here, so it
  // is resolved on the next use against the text it is used with.
  r->last_byte = -1;
}

// The byte the cursor sits on, resolved against this subject. Only needed when
// the program moved the cursor itself and the text is not all ASCII.
static void tsi_regexp_seek(TsRegExp *r, const char *d, int64_t n, int ascii) {
  if (r->last_index == 0) {
    r->last_byte = 0;
    return;
  }
  // The subject already knows whether it is all ASCII, so this asks it rather
  // than measuring: measuring is a walk of the whole text, and a program that
  // assigns `lastIndex` once per match was paying one per match.
  if (ascii) {
    r->last_byte = r->last_index < n ? r->last_index : n;
    return;
  }
  int64_t units = 0, at = 0;
  while (at < n && units < r->last_index) {
    int64_t w;
    M m = {(const unsigned char *)d, n, r, 0};
    uint32_t c = cp_at(&m, at, &w);
    units += c >= 0x10000 ? 2 : 1;
    at += w;
  }
  r->last_byte = at;
}

int64_t ts_regexp_search(TsRegExp *r, TsString *subject) {
  const char *d = ts_str_flatten(subject);
  int64_t n = ts_str_bytes(subject);
  int64_t end;
  int64_t at = search_from(r, (const unsigned char *)d, n, 0, subject->u16len == subject->len, NULL, &end);
  if (at < 0) return -1;
  // node answers an index in UTF-16 code units, which is the byte offset only
  // while the text before the match is ASCII.
  return tsi_utf8_measure(d, (size_t)at);
}

// The shape `runtime/regex.c` drives a matcher through, so a pattern that
// arrived as a string and one the compiler emitted are the same thing to every
// operation over a whole subject.
int64_t tsi_regexp_find(TsRegExp *r, const char *d, int64_t len, int64_t from, int ascii,
                        int64_t *caps) {
  if (from > len) return -1;
  if (r->fn) return ((TsReFn)r->fn)(d, len, from, caps);
  for (uint32_t k = 0; k <= r->groups; k++) {
    caps[2 * k] = -1;
    caps[2 * k + 1] = -1;
  }
  int64_t end = 0;
  int64_t at = search_from(r, (const unsigned char *)d, len, from, ascii, caps, &end);
  if (at < 0) return -1;
  caps[0] = at;
  caps[1] = end;
  return at;
}

// Where a global pattern's next attempt starts, and how the cursor moves after
// one. `exec` needs the same three steps `test` takes, so they are named here
// rather than written twice.
int64_t tsi_regexp_cursor(TsRegExp *r, TsString *subject) {
  // A sticky pattern reads the same cursor a global one does. What differs is
  // that it may only match *at* it, which `anchored` is what says.
  if (!r->global && !r->sticky) return 0;
  if (r->last_byte < 0) {
    tsi_regexp_seek(r, ts_str_flatten(subject), ts_str_bytes(subject),
                    subject->u16len == subject->len);
  }
  return r->last_byte;
}

void tsi_regexp_reset(TsRegExp *r) {
  if (!r->global && !r->sticky) return;
  r->last_index = 0;
  r->last_byte = 0;
}

void tsi_regexp_advance(TsRegExp *r, TsString *subject, int64_t start, int64_t end) {
  if (!r->global && !r->sticky) return;
  const char *d = ts_str_flatten(subject);
  int64_t next = end > start ? end : start + 1;
  if (subject->u16len == subject->len) {
    r->last_index = next;
  } else {
    r->last_index += tsi_utf8_measure(d + r->last_byte, (size_t)(next - r->last_byte));
  }
  r->last_byte = next;
}

const char *tsi_regexp_names(TsRegExp *r) { return r->names; }

int32_t tsi_regexp_groups(TsRegExp *r) {
  return r->fn ? r->fn_groups : (int32_t)r->groups;
}

// Both hand back a string the object goes on holding, so both take a reference
// for the caller: the convention is that what a helper returns is the caller's
// to release, and handing over the one the object keeps frees it underneath.
// Nothing showed while these were interned literals, which are persistent and
// ignore a release; the moment the flags became a built string it was a
// use-after-free.
TsString *ts_regexp_source(TsRegExp *r) {
  ts_str_dup(r->source);
  return r->source;
}

TsString *ts_regexp_flags(TsRegExp *r) {
  ts_str_dup(r->flags_text);
  return r->flags_text;
}
// `/ab+c/gi` written back out, which is what `toString` answers and what the
// inspector prints for one. `assert.throws` matches against it too, which is
// where it was first written and why it used to live in `assert.c`.
TsString *ts_regexp_to_str(TsRegExp *r) {
  TsString *src = ts_regexp_source(r);
  TsString *flags = ts_regexp_flags(r);
  TsBuf b = {NULL, 0, 0};
  tsi_buf_put(&b, "/", 1);
  if (src) tsi_buf_put(&b, ts_str_flatten(src), (size_t)src->len);
  tsi_buf_put(&b, "/", 1);
  if (flags) tsi_buf_put(&b, ts_str_flatten(flags), (size_t)flags->len);
  size_t n = b.len;
  char *bytes = tsi_bump_k(n + 1, TS_K_STR_DATA);
  memcpy(bytes, b.data, n);
  bytes[n] = 0;
  free(b.data);
  ts_str_drop(src);
  ts_str_drop(flags);
  int64_t u16 = tsi_utf8_measure(bytes, n);
  if (u16 < 0) u16 = (int64_t)n;
  return tsi_str_known(bytes, (int64_t)n, u16);
}

// An array of patterns, and an array of match results, need the pair every
// container walks its payload with.
TS_ELEM_OPS(ts_elem_regexp, TsRegExp, ts_regexp_dup, ts_regexp_drop);

int32_t ts_regexp_global(TsRegExp *r) { return r->global; }
int32_t ts_regexp_ignore_case(TsRegExp *r) { return r->ignore_case; }
int32_t ts_regexp_multiline(TsRegExp *r) { return r->multiline; }
int32_t ts_regexp_dot_all(TsRegExp *r) { return r->dot_all; }
int32_t ts_regexp_sticky(TsRegExp *r) { return r->sticky; }
int32_t ts_regexp_unicode(TsRegExp *r) { return r->unicode; }
int32_t ts_regexp_unicode_sets(TsRegExp *r) { return r->unicode_sets; }
int32_t ts_regexp_has_indices(TsRegExp *r) { return r->has_indices; }

// `RegExp.escape`, which answers a pattern matching the argument literally.
//
// The specification escapes the first character by code point when it could
// start an identifier, and every syntax character wherever it appears, which is
// what node prints as `\x61` for a leading `a`.
TsString *ts_regexp_escape(TsString *s) {
  const char *d = ts_str_flatten(s);
  int64_t n = ts_str_bytes(s);
  // Four bytes is the most any one input byte becomes (`\xNN`).
  char *out = tsi_bump_k((size_t)n * 4 + 1, TS_K_STR_DATA);
  int64_t m = 0;
  static const char *hex = "0123456789abcdef";
  for (int64_t i = 0; i < n; i++) {
    unsigned char c = (unsigned char)d[i];
    int lead = (i == 0)
               && ((c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z')
                   || (c >= '0' && c <= '9') || c == '_' || c == '$');
    if (lead || c == '-' ) {
      out[m++] = '\\';
      out[m++] = 'x';
      out[m++] = hex[c >> 4];
      out[m++] = hex[c & 15];
      continue;
    }
    if (strchr("^$\\.*+?()[]{}|/", (char)c) && c != 0) {
      out[m++] = '\\';
      out[m++] = (char)c;
      continue;
    }
    switch (c) {
      case '\t': out[m++] = '\\'; out[m++] = 't'; break;
      case '\n': out[m++] = '\\'; out[m++] = 'n'; break;
      case '\v': out[m++] = '\\'; out[m++] = 'v'; break;
      case '\f': out[m++] = '\\'; out[m++] = 'f'; break;
      case '\r': out[m++] = '\\'; out[m++] = 'r'; break;
      default: out[m++] = (char)c; break;
    }
  }
  out[m] = 0;
  return tsi_str_from_buf(out, (size_t)n * 4 + 1, m, m);
}
