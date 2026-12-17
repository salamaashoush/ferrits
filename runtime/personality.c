// The personality routine, for a language whose only handler takes everything.
//
// `except.c` raises and `emit.rs` writes the pads; this is the third piece the
// unwinder needs, the function it asks about each frame on the way out. It
// used to be `__gxx_personality_v0`, which is in libstdc++ on Linux and
// libc++abi on macOS, and which was the only thing either library was linked
// for in a program that never touches a URL.
//
// What C++'s carries that this does not is the type match: a `catch (Foo &)`
// has to compare the thrown type against a table, walk base classes, adjust
// the pointer for a virtual base, and answer an exception specification.
// JavaScript's `catch` takes everything, so `emit.rs` writes `catch ptr null`
// and there is no type to match, no table to read and no pointer to adjust.
// What is left is decoding the call-site table, which is the whole of this
// file.
//
// The selector the pad is handed is never read: `landing_pad` extracts field
// zero and stores the pair, and `resume` hands the pair back. So the filter
// value only has to say *whether* this frame handles, never which clause did.
#include <stdint.h>
#include <string.h>
#include <unwind.h>

// DWARF exception-header encodings, from the LSB. Only the low four bits say
// how wide the value is; the next three say what it is relative to.
#define TS_PE_OMIT 0xff
#define TS_PE_ABSPTR 0x00
#define TS_PE_ULEB128 0x01
#define TS_PE_UDATA2 0x02
#define TS_PE_UDATA4 0x03
#define TS_PE_UDATA8 0x04
#define TS_PE_SLEB128 0x09
#define TS_PE_SDATA2 0x0a
#define TS_PE_SDATA4 0x0b
#define TS_PE_SDATA8 0x0c
#define TS_PE_PCREL 0x10
#define TS_PE_INDIRECT 0x80

static uintptr_t read_uleb(const uint8_t **p) {
  uintptr_t r = 0;
  unsigned shift = 0;
  uint8_t b;
  do {
    b = *(*p)++;
    r |= (uintptr_t)(b & 0x7f) << shift;
    shift += 7;
  } while (b & 0x80);
  return r;
}

static intptr_t read_sleb(const uint8_t **p) {
  uintptr_t r = 0;
  unsigned shift = 0;
  uint8_t b;
  do {
    b = *(*p)++;
    r |= (uintptr_t)(b & 0x7f) << shift;
    shift += 7;
  } while (b & 0x80);
  // The sign bit of the last group, extended through the rest of the word.
  if (shift < 8u * sizeof r && (b & 0x40)) r |= ~(uintptr_t)0 << shift;
  return (intptr_t)r;
}

// One encoded value, advancing the cursor past it.
//
// `pcrel` is relative to where the value itself sits rather than to anything
// the caller knows, which is why the base is taken before the value is read.
// Every read goes through `memcpy`: the table is a byte stream and nothing in
// it is guaranteed aligned, which `-Wcast-align` is right to refuse.
static uintptr_t read_encoded(const uint8_t **p, uint8_t enc) {
  if (enc == TS_PE_OMIT) return 0;
  const uint8_t *base = *p;
  uintptr_t v;
  switch (enc & 0x0f) {
    case TS_PE_ABSPTR: {
      uintptr_t t;
      memcpy(&t, *p, sizeof t);
      *p += sizeof t;
      v = t;
      break;
    }
    case TS_PE_ULEB128: v = read_uleb(p); break;
    case TS_PE_SLEB128: v = (uintptr_t)read_sleb(p); break;
    case TS_PE_UDATA2: {
      uint16_t t;
      memcpy(&t, *p, sizeof t);
      *p += sizeof t;
      v = t;
      break;
    }
    case TS_PE_UDATA4: {
      uint32_t t;
      memcpy(&t, *p, sizeof t);
      *p += sizeof t;
      v = t;
      break;
    }
    case TS_PE_UDATA8: {
      uint64_t t;
      memcpy(&t, *p, sizeof t);
      *p += sizeof t;
      v = (uintptr_t)t;
      break;
    }
    case TS_PE_SDATA2: {
      int16_t t;
      memcpy(&t, *p, sizeof t);
      *p += sizeof t;
      v = (uintptr_t)(intptr_t)t;
      break;
    }
    case TS_PE_SDATA4: {
      int32_t t;
      memcpy(&t, *p, sizeof t);
      *p += sizeof t;
      v = (uintptr_t)(intptr_t)t;
      break;
    }
    case TS_PE_SDATA8: {
      int64_t t;
      memcpy(&t, *p, sizeof t);
      *p += sizeof t;
      v = (uintptr_t)(intptr_t)t;
      break;
    }
    default: return 0;
  }
  if (v && (enc & 0x70) == TS_PE_PCREL) v += (uintptr_t)base;
  if (v && (enc & TS_PE_INDIRECT)) memcpy(&v, (const void *)v, sizeof v);
  return v;
}

_Unwind_Reason_Code tsi_personality(int version, _Unwind_Action actions,
                                    uint64_t exception_class,
                                    struct _Unwind_Exception *exc,
                                    struct _Unwind_Context *ctx);

_Unwind_Reason_Code tsi_personality(int version, _Unwind_Action actions,
                                    uint64_t exception_class,
                                    struct _Unwind_Exception *exc,
                                    struct _Unwind_Context *ctx) {
  // The class is not read on purpose. C++'s personality checks it to decide
  // whether a type can be matched at all; nothing is matched here, so an
  // exception raised by a foreign library unwinds through these frames and is
  // taken by a `catch` exactly as one of ours is. That is the behaviour
  // `runtime/probes/foreign_unwind.sh` measures.
  (void)exception_class;
  if (version != 1 || ctx == NULL) return _URC_FATAL_PHASE1_ERROR;

  const uint8_t *p = (const uint8_t *)_Unwind_GetLanguageSpecificData(ctx);
  // A frame with no table owns nothing and handles nothing.
  if (p == NULL) return _URC_CONTINUE_UNWIND;

  const uintptr_t region = _Unwind_GetRegionStart(ctx);
  int before = 0;
  const uintptr_t ip = _Unwind_GetIPInfo(ctx, &before);
  // A return address points at the instruction after the call, which for a
  // call in the last range of a region lands one past the end of the table.
  // `before` is set when the address is the faulting instruction itself.
  const uintptr_t pc = before ? ip : ip - 1;

  const uint8_t lp_enc = *p++;
  const uintptr_t lp_start = lp_enc == TS_PE_OMIT ? region : read_encoded(&p, lp_enc);

  // The type table is where a C++ personality would look up a `catch` clause's
  // type. Its offset is stepped over rather than kept, because a catch-all
  // never reads one.
  const uint8_t tt_enc = *p++;
  if (tt_enc != TS_PE_OMIT) (void)read_uleb(&p);

  const uint8_t cs_enc = *p++;
  const uintptr_t cs_len = read_uleb(&p);
  const uint8_t *cs = p;
  const uint8_t *const cs_end = cs + cs_len;
  // The action table follows the call-site table with no header between them,
  // and an action offset is one-based from here.
  const uint8_t *const actions_start = cs_end;

  while (cs < cs_end) {
    const uintptr_t start = read_encoded(&cs, cs_enc);
    const uintptr_t len = read_encoded(&cs, cs_enc);
    const uintptr_t lp = read_encoded(&cs, cs_enc);
    const uintptr_t action = read_uleb(&cs);
    // Call-site offsets are relative to `region` (`_Unwind_GetRegionStart`),
    // while `lp` is relative to `lp_start` (which differs from `region` when
    // machine-function EH splitting places landing pads in a cold section).
    if (pc < region + start || pc >= region + start + len) continue;
    // In range and no pad: this call site owns nothing here.
    if (lp == 0) return _URC_CONTINUE_UNWIND;

    if (actions & _UA_SEARCH_PHASE) {
      // A zero action is a bare cleanup, which releases what the frame held
      // and does not stop the unwind. Anything else is `catch ptr null`, whose
      // filter LLVM writes as a positive index into the type table this never
      // reads.
      if (action == 0) return _URC_CONTINUE_UNWIND;
      const uint8_t *ar = actions_start + action - 1;
      return read_sleb(&ar) > 0 ? _URC_HANDLER_FOUND : _URC_CONTINUE_UNWIND;
    }

    // A forced unwind runs cleanups and is never caught, so a catch pad is
    // skipped rather than entered: entering one would swallow a cancellation
    // that is not ours to answer. Nothing here starts a forced unwind, which
    // makes this a guard rather than a path.
    if ((actions & _UA_FORCE_UNWIND) && action != 0) return _URC_CONTINUE_UNWIND;

    // Phase two. Both kinds of pad are entered the same way; the pad itself
    // knows whether it resumes or handles, so the selector only has to be
    // non-zero where a handler is expected.
    _Unwind_SetGR(ctx, __builtin_eh_return_data_regno(0), (uintptr_t)exc);
    _Unwind_SetGR(ctx, __builtin_eh_return_data_regno(1), action != 0 ? 1u : 0u);
    _Unwind_SetIP(ctx, lp_start + lp);
    return _URC_INSTALL_CONTEXT;
  }
  return _URC_CONTINUE_UNWIND;
}
