// Throwing, and the table-driven unwind that carries a value out through the
// frames between the throw and the catch.
#include "rt.h"
#include "except.h"

#include <string.h>
#include "text.h"

#include <stdlib.h>
#include <unwind.h>
#if defined(TS_RC_CHECK) && !defined(__wasi__)
#include <execinfo.h>
#endif

// --------------------------------------------------------------- exceptions
//
// Table driven, the way clang, gcc, rustc and swiftc all do it. `throw` raises
// an `_Unwind_Exception` carrying our own class word; the unwinder walks DWARF
// CFI, runs the cleanup pads `emit.rs` puts on every frame that owns a counted
// value, and stops at the first catch-all. Nothing is written before a call
// and there is no handler stack, so a `try` that never throws costs nothing.
//
// `__gxx_personality_v0` does the walking. A foreign exception needs no LSDA
// parsed and no type matching, because JavaScript's `catch` takes everything;
// `runtime/probes/foreign_unwind.sh` is the proof and wants re-running on any
// new platform.

typedef struct TsExc {
  struct _Unwind_Exception hdr;
} TsExc;

// "TSLLVM\0\0": not C++'s class word, so the personality treats it as foreign.
#define TS_EXC_CLASS 0x54534C4C564D0000ULL

// The thrown value itself never lives in the header. A catch reads it here
// before anything else can raise, which is what lets the header be freed the
// moment a handler takes control.
// Per thread, and that is not a detail. A raise writes this before it looks
// for a handler and the handler reads it back, so two threads raising at once
// would leave one of them reading the other's value. `tsllvm:parallel` makes
// that ordinary rather than exotic: a body that throws throws on every slice
// that reaches the same element.
_Thread_local void *tsi_exc = NULL;
// How to count what was thrown, from the type at the `throw` site. A value
// thrown once and caught once needs none of this, and neither does a value
// that is not counted. It exists because a rejected promise hands the same
// value to every `await` of it, and each of those takes ownership of it.
_Thread_local const TsElemOps *tsi_exc_ops = NULL;

// The Itanium ABI requires `_Unwind_Exception` to be double-word aligned, and
// the unwinder reads it there. The bump allocator hands out eight-aligned
// payloads, a block being a header and then the value, so this one comes from
// `aligned_alloc` instead. A throw is rare enough that a malloc a time costs
// nothing, and the alternative is a rule every other allocation would have to
// keep for the sake of this one.
#define TS_ROUND16(n) (((n) + 15u) & ~(size_t)15u)
#define TS_EXC_BLOCK TS_ROUND16(sizeof(TsExc))

static void exc_cleanup(_Unwind_Reason_Code r, struct _Unwind_Exception *e) {
  (void)r;
  tsi_stat_release(TS_EXC_BLOCK);
  free(e);
}

void *ts_current_exc(void) { return tsi_exc; }

// The same value as an `unknown`, which is what an unannotated `catch` binds.
//
// An exception travels as the value and its counting operations and carries no
// tag: an `unknown` is a word the compiler lays out and the runtime only
// borrows one. The operations know enough to build it. `any` says which of the
// six shapes the value is, and for everything else `desc` says which id a box
// would carry, which is the seventh.
//
// It is built here rather than at the `throw` for two reasons. A throw nobody
// catches then pays nothing, and the runtime throws too: an `Error` it raised
// on its own would otherwise need the same boxing at every site that raises
// one. The reference `ts_throw` handed over is the reference the tagged word
// carries, so the release pass drops it exactly once whichever shape it took.
// The same, for a handler the compiler reached by a jump rather than by the
// unwinder.
//
// A `throw` whose handler is in the same frame stores the value and its
// element operations and branches, and both are constants at the store. While
// the two were plain globals LLVM forwarded them into the read below and
// folded the switch and the described box under it away; it will not forward
// through a thread-local, and `tsi_exc` had to become one the moment two
// threads could raise at once.
//
// So the emitter passes them instead. What is inlined at the jump is this,
// with `ops` a constant, and the switch folds again for the same reason it
// used to. `benchmarks/micro/throws.ts` is what measures it.
void *ts_exc_unknown_of(void *v, const TsElemOps *ops) {
  if (!v) return NULL;
  int slot;
  switch (ops ? ops->any : TSI_ANY_NONE) {
    case TSI_ANY_UNKNOWN: return v;
    case TSI_ANY_STR: slot = TSI_UNK_STR; break;
    case TSI_ANY_BOOL: slot = TSI_UNK_BOOL; break;
    case TSI_ANY_ARR: slot = TSI_UNK_ARR; break;
    case TSI_ANY_REC: slot = TSI_UNK_REC; break;
    default: return tsi_unknown_desc(v, ops ? ops->desc : -1);
  }
  return tsi_unknown(v, slot);
}

void *tsi_unknown_num(double v) {
  uint64_t bits;
  memcpy(&bits, &v, sizeof bits);
  if (bits == TS_OPT_NUM_UNDEF) return NULL;
  if (bits == TS_OPT_NUM_NULL) return tsi_null;
  void *cell = ts_alloc_raw(8, TS_OBJ_PLAIN);
  memcpy(cell, &v, sizeof v);
  return tsi_unknown(cell, TSI_UNK_NUM);
}

void *ts_current_exc_unknown(void) {
  return ts_exc_unknown_of(tsi_exc, tsi_exc_ops);
}

// The same value, for a handler that does not name it.
//
// `catch (e)` gives the reference `ts_throw` handed over to a local, and the
// release pass drops it when that local dies. `catch { }` binds nothing, so
// without this nobody ever takes it and every caught exception leaks the value
// it carried: 128 bytes a throw, invisible to `--rc-check` because no count
// goes wrong, only one that never comes back down.
//
// The ops rather than a type is what makes this the runtime's job. A `throw`
// site knows what it threw and a bare `catch` does not, and the pair is
// already here because a rejected promise hands the same value to every
// `await` of it.
void ts_discard_exc(void) {
  void *e = tsi_exc;
  const TsElemOps *ops = tsi_exc_ops;
  tsi_exc = NULL;
  tsi_exc_ops = NULL;
  if (e && ops && ops->drop) ops->drop(e);
}

// A catch pad's first act, and the reason libc++abi's own handler stack is
// deliberately not involved. `__cxa_begin_catch` held across a handler body
// calls `std::terminate` as soon as that body raises again, and
// `catch (e) { throw e }` does exactly that. Deleting the exception here
// keeps the accounting ours and costs one call.
// `runtime/probes/nested_foreign_catch.sh` is the measurement.
void ts_exc_release(void *hdr) {
#ifdef __wasm__
  // libunwind's `_Unwind_DeleteException` is the same call, but the object
  // was never handed to an unwinder here: `ts_throw` below raised it with
  // the `throw` instruction, so it is freed the way it was made.
  exc_cleanup(_URC_FOREIGN_EXCEPTION_CAUGHT, (struct _Unwind_Exception *)hdr);
#else
  _Unwind_DeleteException((struct _Unwind_Exception *)hdr);
#endif
}

// A pad that only released what its frame held, raising the same object
// again. On a native target a pad does not need this: it resumes the unwind
// already in progress. A WebAssembly pad catches outright, `try_table` having
// no cleanup clause, so what it caught is thrown again from here and the
// search for a handler starts over one frame further out.
[[noreturn]] void ts_exc_rethrow(void *hdr) {
#ifdef __wasm__
  __builtin_wasm_throw(0, hdr);
#else
  _Unwind_RaiseException((struct _Unwind_Exception *)hdr);
  tsi_print_uncaught(tsi_exc, tsi_exc_ops, 0);
  exit(1);
#endif
}

// What a throw nothing caught comes to, reported the way node reports one.
//
// A native `ts_throw` reports it itself, `_Unwind_RaiseException` having
// returned to say there was no handler. A WebAssembly `throw` with no handler
// is a trap the engine describes in its own words, so the program's entry
// carries one catch-all and hands what it caught here.
[[noreturn]] void ts_exc_uncaught(void *hdr) {
  // The entry's pad hands over the header it caught, which is this frame's
  // to free, as any catch's is.
  if (hdr) ts_exc_release(hdr);
  tsi_uncaught_caught();
  exit(1);
}

// Emitted by the compiler, which is the side that can write a landing pad.
// These weak definitions are what a program that never needed one, and the
// runtime's own tests, link instead: they call straight through.
int32_t tsi_guard(void (*)(void *), void *);
void tsi_protect(void (*)(void *), void (*)(void *), void *);

__attribute__((weak, visibility("hidden"))) int32_t tsi_guard(void (*fn)(void *), void *arg) {
  fn(arg);
  return 0;
}

__attribute__((weak, visibility("hidden"))) void tsi_protect(void (*body)(void *), void (*cleanup)(void *), void *arg) {
  body(arg);
  cleanup(arg);
}

int32_t tsi_guarded(void (*fn)(void *), void *arg) {
  return tsi_guard(fn, arg);
}

void tsi_protected(void (*body)(void *), void (*cleanup)(void *), void *arg) {
  tsi_protect(body, cleanup, arg);
}

_Thread_local TsUncaught tsi_uncaught_hook;

// Emitted by the compiler, which is the side that knows which classes derive
// from `Error`: by the counting operations a value was thrown with, and by the
// id an `unknown` boxes one under.
int32_t tsi_ops_is_error(const TsElemOps *);
int32_t tsi_desc_is_error(int64_t);

__attribute__((weak, visibility("hidden"))) int32_t tsi_ops_is_error(const TsElemOps *ops) {
  (void)ops;
  return 0;
}

__attribute__((weak, visibility("hidden"))) int32_t tsi_desc_is_error(int64_t id) {
  (void)id;
  return 0;
}

void *tsi_error_of(void *v, const TsElemOps *ops) {
  if (!v || !ops) return NULL;
  if (ops == tsi_error_ops || tsi_ops_is_error(ops)) return v;
  // Rethrown out of a `catch` binding, which holds what it caught as an
  // `unknown`: a class instance in one is a described box, its id first.
  if (ops != tsi_unknown_ops || !tsi_unknown_ready()) return NULL;
  uintptr_t bits = (uintptr_t)v;
  if (tsi_unknown_slot[bits & 7] != TSI_UNK_DESC) return NULL;
  const char *box = (const char *)(bits & ~(uintptr_t)7);
  int64_t id;
  void *inner;
  memcpy(&id, box, sizeof id);
  memcpy(&inner, box + 8, sizeof inner);
  return tsi_desc_is_error(id) ? inner : NULL;
}

// What node prints for a thrown value that is not an `Error`, which is the
// value itself: a string as its text and a number, a boolean or `null` as
// their words. An object is a walk over its fields that only the program's
// own printer can make, so it is named rather than written out.
TsString *tsi_thrown_text(void *v, const TsElemOps *ops) {
  TsString *text = NULL;
  int32_t any = ops ? ops->any : TSI_ANY_NONE;
  if (any == TSI_ANY_STR) {
    text = v;
    if (text) ts_str_dup(text);
  } else if (any == TSI_ANY_UNKNOWN && tsi_unknown_ready()) {
    uintptr_t bits = (uintptr_t)v;
    void *bare = (void *)(bits & ~(uintptr_t)7);
    switch (v ? tsi_unknown_slot[bits & 7] : TSI_UNK_NULL) {
      case TSI_UNK_STR:
        text = bare;
        ts_str_dup(text);
        break;
      case TSI_UNK_NUM: {
        double d;
        memcpy(&d, bare, sizeof d);
        text = ts_num_to_str(d);
        break;
      }
      case TSI_UNK_BOOL: text = ts_str_new_lit(v == tsi_unknown_true ? "true" : "false"); break;
      case TSI_UNK_NULL: text = ts_str_new_lit(v ? "null" : "undefined"); break;
      default: break;
    }
  }
  return text ? text : ts_str_new_lit("Uncaught: a thrown object that is not an Error");
}

static void print_thrown(void *v, const TsElemOps *ops) {
  TsString *text = tsi_thrown_text(v, ops);
  if (text) {
    fwrite(ts_str_flatten(text), 1, (size_t)text->len, stderr);
    fputc('\n', stderr);
    ts_str_drop(text);
  }
}

void tsi_print_uncaught(void *exc, const TsElemOps *ops, int32_t rejection) {
  void *err = tsi_error_of(exc, ops);
  if (err) tsi_print_error(rejection ? "Uncaught (in promise) Error" : "Uncaught Error", err);
  else print_thrown(exc, ops);
}

void tsi_uncaught(void *exc, const TsElemOps *ops, int32_t rejection) {
  if (tsi_uncaught_hook) {
    tsi_uncaught_hook(exc, ops, rejection);
    return;
  }
  tsi_print_uncaught(exc, ops, rejection);
  exit(1);
}

void tsi_uncaught_caught(void) {
  void *exc = tsi_exc;
  const TsElemOps *ops = tsi_exc_ops;
  tsi_exc = NULL;
  tsi_exc_ops = NULL;
  tsi_uncaught(exc, ops, 0);
}

// Where `message` sits inside an Error, in bytes. Subclassing `Error` makes it
// polymorphic and puts the vtable pointer in slot zero, moving the message
// along; only the compiler knows which, so it says so once at startup. Reading
// offset zero unconditionally printed the vtable pointer as a string, which on
// a thrown subclass wrote whatever followed it in memory to stderr.
size_t tsi_error_msg_off = 0;
size_t tsi_error_name_off = 0;
size_t tsi_error_size = 0;
void *tsi_error_vtable = NULL;
const TsElemOps *tsi_error_ops = NULL;
// The header word a program-built `Error` carries, or zero for the plain
// one: the layout is numbered and traced where it holds a `cause`, and a
// value the collector is offered has to say which layout it is.
static int32_t error_kind = 0;

void ts_set_error_layout(int64_t off, int64_t name_off, int64_t size, void *vtable,
                         const TsElemOps *ops, int64_t kind) {
  tsi_error_msg_off = (size_t)off;
  tsi_error_name_off = (size_t)name_off;
  tsi_error_size = (size_t)size;
  tsi_error_vtable = vtable;
  tsi_error_ops = ops;
  error_kind = (int32_t)kind;
}

// Where an `Error` keeps its `cause`, which is an `unknown`, so what the
// runtime puts there is an error boxed the way a caught one is.
static size_t error_cause_off;

void ts_set_error_cause(int64_t off) { error_cause_off = (size_t)off; }

void tsi_error_set_cause(void *e, void *cause) {
  if (!cause) return;
  if (!e || !error_cause_off || !tsi_error_ops || tsi_error_ops->desc < 0) {
    if (tsi_error_ops) tsi_error_ops->drop(cause);
    return;
  }
  void *boxed = tsi_unknown_desc(cause, tsi_error_ops->desc);
  memcpy((char *)e + error_cause_off, &boxed, sizeof boxed);
}

// Where an `Error` keeps a `stack` the program wrote, in a program that writes
// one. The slot is empty until something does: a stack nothing wrote is the
// header, which is not stored.
static size_t error_stack_off;

void ts_set_error_stack(int64_t off) { error_stack_off = (size_t)off; }

TsString *tsi_error_stack_of(void *err) {
  if (!err || !error_stack_off) return NULL;
  TsString *stack;
  memcpy(&stack, (const char *)err + error_stack_off, sizeof stack);
  return stack;
}

void tsi_error_set_stack(void *err, TsString *stack) {
  if (!err || !error_stack_off) return;
  memcpy((char *)err + error_stack_off, &stack, sizeof stack);
}

// The compiler supplies the built-in subclasses reachable in this program.
// Their inherited fields use the base offsets, while size, vtable and tracing
// identity belong to the actual class.
typedef struct TsErrorLayout {
  const char *name;
  int64_t size;
  void *vtable;
  int64_t kind;
} TsErrorLayout;

static const TsErrorLayout *named_error_layouts;
static int64_t named_error_count;

void ts_set_named_error_layouts(const void *layouts, int64_t count) {
  named_error_layouts = layouts;
  named_error_count = count;
}

// Where an `Error` keeps each optional number a program gave it, `errno` and
// `port` among them. A pointer's absence is the zero the allocator hands back
// and a number's is not: it is one of the spare NaNs, so an error built here
// with nothing written there answered 0 for a property it does not have.
static const int64_t *error_absent_offs;
static int64_t error_absent_count;

void ts_set_error_absent(const int64_t *offsets, int64_t n) {
  error_absent_offs = offsets;
  error_absent_count = n;
}

static void *error_alloc(size_t size, void *vtable, int32_t kind) {
  void *e = ts_alloc((int64_t)size);
  if (kind) ts_header(e)->kind = kind;
  if (vtable) memcpy(e, &vtable, sizeof vtable);
  uint64_t absent = TS_OPT_NUM_UNDEF;
  for (int64_t i = 0; i < error_absent_count; i++) {
    memcpy((char *)e + error_absent_offs[i], &absent, sizeof absent);
  }
  return e;
}

void *tsi_error_alloc(void) {
  return error_alloc(tsi_error_size, tsi_error_vtable, error_kind);
}

// The message of a thrown Error, or NULL when there is none to print. Read
// through memcpy: the offset is a multiple of eight and the object is aligned,
// but nothing in the types says so and a cast asserts an alignment the
// compiler cannot check.
static TsString *error_message(void *exc) {
  if (!exc) return NULL;
  TsString *msg;
  memcpy(&msg, (const char *)exc + tsi_error_msg_off, sizeof msg);
  return msg;
}

// What the error calls itself, which is what node prints in front of the
// message. A subclass assigns it in its constructor and the synthesised one
// fills in `Error`; a program that declared its own `Error` may have no such
// field, and then there is nothing to read.
static TsString *error_name(void *exc) {
  if (!exc || tsi_error_name_off == 0) return NULL;
  TsString *n;
  memcpy(&n, (const char *)exc + tsi_error_name_off, sizeof n);
  return n;
}

TsString *tsi_error_message_of(void *err) { return error_message(err); }
TsString *tsi_error_name_of(void *err) { return error_name(err); }

// Shared Error.prototype.toString formatting after reading the properties.
// A null name or message represents the corresponding undefined default.
TsString *ts_error_format(TsString *own, TsString *msg) {
  TsString *head = own ? (ts_str_dup(own), own) : ts_str_new_lit("Error");
  // The message belongs to the error, and `ts_str_concat` borrows what it is
  // given and takes its own references, so only what is built here is dropped.
  if (!msg || msg->len == 0) return head;
  if (head->len == 0) {
    ts_str_drop(head);
    ts_str_dup(msg);
    return msg;
  }
  TsString *colon = ts_str_new_lit(": ");
  TsString *pre = ts_str_concat(head, colon);
  ts_str_drop(head);
  ts_str_drop(colon);
  TsString *out = ts_str_concat(pre, msg);
  ts_str_drop(pre);
  return out;
}

TsString *ts_error_to_str(void *exc) {
  return ts_error_format(error_name(exc), error_message(exc));
}

void tsi_print_error(const char *what, void *exc) {
  // node reports an uncaught error by its `stack`, so one the program wrote is
  // what is printed. `getStackString` falls back to the header for an empty
  // one, as it does for one that is not there.
  TsString *stack = tsi_error_stack_of(exc);
  if (stack && stack->len) {
    fwrite(ts_str_flatten(stack), 1, (size_t)stack->len, stderr);
    fputc('\n', stderr);
    return;
  }
  TsString *msg = error_message(exc);
  TsString *own = error_name(exc);
  if (own && own->len) {
    fwrite(ts_str_flatten(own), 1, (size_t)own->len, stderr);
  } else {
    fputs(what, stderr);
  }
  if (msg) {
    fputs(": ", stderr);
    fwrite(ts_str_flatten(msg), 1, (size_t)msg->len, stderr);
  }
  fputc('\n', stderr);
}

void *tsi_error_named(const char *name, const char *message);

// An `Error` the runtime made, which is what every rejection a helper writes
// carries. It is `tsi_error_named` with the base name because the name is a
// field a program reads: an object with the message filled in and the name
// left null answered `.name` as a string that is not there, and printing one
// walked whatever the null pointed at. The two were separate for as long as
// nothing asked.
void *tsi_error_new(const char *message) {
  return tsi_error_named("Error", message);
}

// Shared by immediate throws and asynchronous rejections. The name chooses
// an allocation once; changing the object's name later never changes its class.
void *tsi_error_named(const char *name, const char *message) {
  if (!tsi_error_size) return NULL;
  TsString *own = ts_str_new_lit(name);
  TsString *msg = ts_str_new_lit(message);
  void *e = tsi_error_strings(name, own, msg);
  ts_str_drop(own);
  ts_str_drop(msg);
  return e;
}

void *tsi_dom_exception(const char *name, const char *message) {
  if (!tsi_error_size) return NULL;
  TsString *own = ts_str_new_lit(name);
  TsString *msg = ts_str_new_lit(message);
  void *e = tsi_error_strings("DOMException", own, msg);
  ts_str_drop(own);
  ts_str_drop(msg);
  return e;
}

double ts_error_dom_code(void *exception) {
  static const struct {
    const char *name;
    size_t length;
    double code;
  } codes[] = {
#define DOM_CODE(name, code) {name, sizeof(name) - 1, code}
    DOM_CODE("IndexSizeError", 1),
    DOM_CODE("HierarchyRequestError", 3),
    DOM_CODE("WrongDocumentError", 4),
    DOM_CODE("InvalidCharacterError", 5),
    DOM_CODE("NoModificationAllowedError", 7),
    DOM_CODE("NotFoundError", 8),
    DOM_CODE("NotSupportedError", 9),
    DOM_CODE("InUseAttributeError", 10),
    DOM_CODE("InvalidStateError", 11),
    DOM_CODE("SyntaxError", 12),
    DOM_CODE("InvalidModificationError", 13),
    DOM_CODE("NamespaceError", 14),
    DOM_CODE("InvalidAccessError", 15),
    DOM_CODE("TypeMismatchError", 17),
    DOM_CODE("SecurityError", 18),
    DOM_CODE("NetworkError", 19),
    DOM_CODE("AbortError", 20),
    DOM_CODE("URLMismatchError", 21),
    DOM_CODE("QuotaExceededError", 22),
    DOM_CODE("TimeoutError", 23),
    DOM_CODE("InvalidNodeTypeError", 24),
    DOM_CODE("DataCloneError", 25),
#undef DOM_CODE
  };
  TsString *name = error_name(exception);
  if (!name) return 0;
  const char *text = tsi_bytes(name);
  for (size_t i = 0; i < sizeof(codes) / sizeof(codes[0]); i++) {
    if ((uint64_t)name->len == codes[i].length &&
        memcmp(text, codes[i].name, codes[i].length) == 0) return codes[i].code;
  }
  return 0;
}

void *tsi_error_strings(const char *type, TsString *name, TsString *message) {
  if (!tsi_error_size) return NULL;
  void *e = NULL;
  for (int64_t i = 0; i < named_error_count; ++i) {
    const TsErrorLayout *layout = &named_error_layouts[i];
    if (strcmp(type, layout->name) == 0) {
      e = error_alloc((size_t)layout->size, layout->vtable, (int32_t)layout->kind);
      break;
    }
  }
  if (!e) e = tsi_error_alloc();
  ts_str_dup(message);
  memcpy((char *)e + tsi_error_msg_off, &message, sizeof message);
  if (tsi_error_name_off) {
    ts_str_dup(name);
    memcpy((char *)e + tsi_error_name_off, &name, sizeof name);
  }
  return e;
}

[[noreturn]] void ts_throw(void *exc, const TsElemOps *ops) {
  tsi_exc = exc;
  tsi_exc_ops = ops;
  TsExc *e = aligned_alloc(16, TS_EXC_BLOCK);
  if (!e) {
    fputs("tsllvm: out of memory\n", stderr);
    exit(1);
  }
  tsi_stat_req_k(TS_EXC_BLOCK, TS_K_MISC);
  tsi_stat_reserve(TS_EXC_BLOCK);
  e->hdr.exception_class = TS_EXC_CLASS;
  e->hdr.exception_cleanup = exc_cleanup;
#ifdef __wasm__
  // The exception-handling proposal's `throw`, under the tag C++ throws
  // under, which libunwind defines once for the module. There is no second
  // phase and no personality: every pad the emitter writes takes everything,
  // and one with no handler is the entry's, which reports it.
  __builtin_wasm_throw(0, &e->hdr);
#else
  _Unwind_RaiseException(&e->hdr);
  // Phase one found no catch-all anywhere on the stack, which a program's
  // entry and its loop both carry, so this is a thread with neither: nothing
  // has been unwound and this is still the throwing frame.
  tsi_print_uncaught(exc, ops, 0);
  exit(1);
#endif
}

[[noreturn]] void tsi_throw_named(const char *name, const char *message) {
#if defined(TS_RC_CHECK) && !defined(__wasi__)
  // Where the runtime raised it, for a program built to be debugged: the
  // error carries no position of the program's, and a `catch` upstream may
  // swallow it whole. `TSLLVM_TRACE_THROWS=1` under `--rc-check` and nothing
  // otherwise.
  if (getenv("TSLLVM_TRACE_THROWS")) {
    fprintf(stderr, "tsllvm: throwing %s: %s\n", name, message);
    void *fr[40];
    int nf = backtrace(fr, 40);
    backtrace_symbols_fd(fr, nf, 2);
  }
#endif
  if (!tsi_error_size) tsi_throw_message(message);
  ts_throw(tsi_error_named(name, message), tsi_error_ops);
}

[[noreturn]] void tsi_throw_dom(const char *name, const char *message) {
  if (!tsi_error_size) tsi_throw_message(message);
  ts_throw(tsi_dom_exception(name, message), tsi_error_ops);
}

[[noreturn]] void tsi_throw_message(const char *message) {
  if (!tsi_error_size) {
    fputs("Uncaught Error: ", stderr);
    fputs(message, stderr);
    fputc('\n', stderr);
    exit(1);
  }
  // Through the one constructor that fills the name as well: an error made
  // with only its message answered `.name` by reading a null.
  TsString *msg = ts_str_new_lit(message), *name = ts_str_new_lit("Error");
  void *err = tsi_error_strings("Error", name, msg);
  ts_str_drop(msg);
  ts_str_drop(name);
  ts_throw(err, tsi_error_ops);
}
