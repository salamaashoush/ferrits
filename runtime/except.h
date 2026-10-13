// Throwing, and the pieces of the Error class the compiler hands the runtime
// so a synthesised error is laid out exactly as a declared one.
#ifndef TS_EXCEPT_H
#define TS_EXCEPT_H

#include "rt.h"

extern _Thread_local void *tsi_exc;
extern _Thread_local const TsElemOps *tsi_exc_ops;
extern size_t tsi_error_msg_off;
extern size_t tsi_error_name_off;
extern size_t tsi_error_size;
extern void *tsi_error_vtable;
extern const TsElemOps *tsi_error_ops;

void tsi_print_error(const char *what, void *exc);
void *tsi_error_alloc(void);
[[noreturn]] void ts_throw(void *exc, const TsElemOps *ops);
[[noreturn]] void ts_exc_rethrow(void *hdr);
[[noreturn]] void ts_exc_uncaught(void *hdr);

// A callback the loop runs, run under the one catch-all the program emits,
// `tsi_guard`. An exception nothing caught then unwinds every frame between,
// running each `finally` and each release, before it is reported, where
// reporting it from the throwing frame skipped them all. Answers whether it
// threw, the value being in `tsi_exc` and `tsi_exc_ops` for the caller.
int32_t tsi_guarded(void (*fn)(void *), void *arg);

// `body(arg)` and then `cleanup(arg)`, the cleanup running whether the body
// returned or a throw is passing through it on its way out. What a C frame
// holds across a callback is let go this way rather than by a `cleanup`
// attribute: clang gives C `__gcc_personality_v0`, and under WebAssembly's
// exceptions a pad of that personality ran its cleanup twice and swallowed
// the throw, so the call it was in returned normally. `tsi_protect` is
// emitted by the compiler with a pad of the program's own personality.
void tsi_protected(void (*body)(void *), void (*cleanup)(void *), void *arg);

// What this thread does with an exception nothing caught, or with a rejection
// nothing took, which it is handed a reference to. The main thread's is
// node's: print it and exit 1. A worker hands it to its parent and stops.
typedef void (*TsUncaught)(void *exc, const TsElemOps *ops, int32_t rejection);
extern _Thread_local TsUncaught tsi_uncaught_hook;
void tsi_uncaught(void *exc, const TsElemOps *ops, int32_t rejection);
// The report the main thread's rule prints, to standard error.
void tsi_print_uncaught(void *exc, const TsElemOps *ops, int32_t rejection);
// The `Error` a thrown value is, where it is one, whether it was thrown as
// itself, as a subclass, or out of a `catch` binding holding an `unknown`.
void *tsi_error_of(void *v, const TsElemOps *ops);
// An `Error`'s two strings, borrowed, either of which may be absent.
TsString *tsi_error_message_of(void *err);
TsString *tsi_error_name_of(void *err);
// The `stack` a program wrote on an error, borrowed, or NULL where it wrote
// none; and the same slot filled, which takes over the reference it is handed.
TsString *tsi_error_stack_of(void *err);
void tsi_error_set_stack(void *err, TsString *stack);
// What node prints for a thrown value that is not an `Error`, owned.
TsString *tsi_thrown_text(void *v, const TsElemOps *ops);
// The same for what the last `tsi_guarded` caught, taken out of the two
// thread-locals first.
void tsi_uncaught_caught(void);

// Throws the program's own `Error` carrying this message, which is how the
// runtime reports a failure a `try` is meant to catch. The layout comes from
// `ts_set_error_layout`: extending `Error` puts a vtable pointer in front of
// the message, so filling one in by hand rather than asking would make every
// offset wrong. A program that declares no `Error` has nothing to catch, so
// this reports and stops instead.
[[noreturn]] void tsi_throw_message(const char *message);

// The same, filling in the `name` node's own error would have had:
// `SyntaxError` for a document that does not parse. A program that declared an
// `Error` with no `name` field has nowhere to put it, and falls back to the
// message alone.
[[noreturn]] void tsi_throw_named(const char *name, const char *message);

// The same object without the throw, for a runtime that has to hand an `Error`
// to a listener rather than raise one. Answers NULL where the program declares
// no `Error`, which is a program that could not have registered a listener
// taking one either.
void *tsi_error_new(const char *message);

// The same with the `name` filled in, for a rejection that has to read as
// node's: `fetch` rejects with a `TypeError` where the URL will not parse and
// with an `Error` where the connection failed. Reachable built-in subclasses
// use their compiler-supplied layouts, preserving `instanceof` as well as name. A program whose `Error` has no `name` field gets the message
// alone, exactly as `tsi_throw_named` does.
void *tsi_error_named(const char *name, const char *message);
void *tsi_error_strings(const char *type, TsString *name, TsString *message);
// Puts `cause` on `e` as its `cause`, taking the reference; dropped where the
// program has nowhere to hold one.
void tsi_error_set_cause(void *e, void *cause);
void *tsi_dom_exception(const char *name, const char *message);
[[noreturn]] void tsi_throw_dom(const char *name, const char *message);
double ts_error_dom_code(void *exception);

// The value being handled, and letting go of it. `wasm.c` uses both: a
// `try_table` asks what it caught before deciding whether the clause list
// takes it, and a handler that takes it without binding a reference gives it
// back here.
void *ts_current_exc(void);
// The same value as an `unknown`, which is what an unannotated `catch` binds.
void *ts_current_exc_unknown(void);
// A value as the `unknown` its element operations say it is, the reference
// handed over travelling in the tagged word. A cursor over a table whose type
// said nothing of its keys uses it for the same reason a handler does.
void *ts_exc_unknown_of(void *v, const TsElemOps *ops);
// A number as an `unknown`: its own eight-byte cell, or `undefined` and
// `null` for the two payloads an optional number spells them with.
void *tsi_unknown_num(double v);

void ts_discard_exc(void);

// `String(e)` for an error: its name and its message, which is what node
// matches a `throws` pattern against. Declared here rather than only in the
// table because `assert.c` calls it.
TsString *ts_error_to_str(void *exc);
TsString *ts_error_format(TsString *name, TsString *message);

#endif
