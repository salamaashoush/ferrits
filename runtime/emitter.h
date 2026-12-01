// Listeners, for every object that has them.
//
// This is the half of `node:events` that has nothing to do with what is
// emitting: a list per event, appended in registration order, with `once` and
// `off`. `net.Socket` was the first to need it and `dgram.Socket` and
// `http.Server` need exactly the same thing, so it is here rather than three
// times over. What stays with each of them is what they emit and when.
//
// None of this owns a descriptor or leaves work on the loop, and it exports
// nothing under `ts_`, so it is not a unit that owns the loop.
//
// The rules below are the ones that are easy to get subtly different in a
// second copy, which is the argument for there being one:
//
//   listeners run in the order they were registered, which is why the list is
//     appended to rather than pushed onto.
//   a `once` listener is unlinked before it runs, so one that makes the same
//     event fire again cannot see itself still registered.
//   `off` matches by function identity and removes the first match, so a
//     lambda written at the `off` call removes nothing, there and here.
//   a listener may register another, remove another, or take the emitter
//     down while the list is being walked.
#ifndef TS_EMITTER_H
#define TS_EMITTER_H

#include "rt.h"

#include <stdbool.h>

typedef struct TsListener TsListener;

// Which of the four a registration is. The compiler passes it, so `on`,
// `once`, `off` and the `on*` setter are one helper per event rather than
// four.
//
// `TS_LISTEN_SET` is the standard's event handler attribute: `ws.onmessage =
// f` replaces whatever the last assignment put there and keeps its place in
// the list, which is what the specification says and is why it is a mode
// rather than a slot beside the list. Assigning twice does not register
// twice, and it does not disturb an `addEventListener` either side of it.
enum {
  TS_LISTEN_ON = 0,
  TS_LISTEN_ONCE = 1,
  TS_LISTEN_OFF = 2,
  TS_LISTEN_SET = 3
};

// Which shape a listener was registered under, because one event has both.
//
// `sock.on("message", (bytes, binary) => ...)` is `ws`'s and takes the event's
// arguments positionally; `sock.addEventListener("message", ev => ...)` is the
// standard's and takes one event object. They share a list so that the order
// they run in is the order they were registered in, which is what the
// specification requires of a program that mixes the two spellings.
enum { TS_SHAPE_ARGS = 0, TS_SHAPE_EVENT = 1 };

// `on`, `once`, `off` or the setter against one event's list, positionally.
//
// Answers whether an `off` removed anything, which is what node's
// `channel.unsubscribe` reports and what every other caller ignores: a
// listener that was never registered is `false` there rather than a silent
// no-op.
int32_t tsi_listen(TsListener **head, void *cb, int32_t mode);
// The same, for a listener that takes an event object.
int32_t tsi_listen_as(TsListener **head, void *cb, int32_t mode, int32_t shape);
// The callback installed by an `on*` event handler setter (retained), or NULL.
void *tsi_get_handler(const TsListener *head, int32_t shape);

// Every listener on the list, in order.
//
// `n` is how many arguments the event hands over, which is a property of the
// event and is fixed: `close` takes none, `data` takes a chunk, a datagram's
// `message` takes the bytes and where they came from, and an `EventSource`'s
// takes the data, the name the server chose and the id it carried. A closure is called through a
// pointer, so the count has to be the one the type declared and not the one
// the source happened to write; `infer.rs` pads a lambda's parameters for
// exactly that reason.
void tsi_emit(TsListener **head, void *const *args, int32_t n);

// The two shapes that are not worth an array at the call.
void tsi_emit0(TsListener **head);
void tsi_emit1(TsListener **head, void *arg);

// Every listener borrows what it is handed, so an error made for the event is
// still the emitter's afterwards: this emits it and gives it back.
void tsi_emit_error(TsListener **head, void *error);

// The two shapes an argument that is not a pointer needs.
//
// `tsi_emit` hands every argument over as a `void *`, which is what every
// event whose parameters are all objects needs and is wrong for anything else:
// a `boolean` parameter is an `i1` and a `number` is a `double`, and neither
// travels in the register a pointer does. A shape per signature is what keeps
// the call through the pointer the type the callee was compiled as, which is
// what a control-flow integrity check looks at.
//
// `data` is a WebSocket's message, bytes and whether the frame was binary;
// `close` is its close, a code and a reason.
void tsi_emit_data(TsListener **head, void *bytes, bool binary);
void tsi_emit_close(TsListener **head, double code, void *reason);
// One `number`, which is a worker's message and a worker's exit code.
void tsi_emit_num(TsListener **head, double v);
// A listener handed one `boolean`, which is neither a pointer nor a double.
void tsi_emit_bool(TsListener **head, bool v);

// Whether anything is listening, which is what an emitter asks before it
// builds the value it would otherwise hand over.
int tsi_listening(const TsListener *head);

// Which shapes are registered, as a bit per `TS_SHAPE_*`, so that zero is
// nothing listening at all.
//
// One walk answering both questions an emitter has: whether to build the
// value, and whether any of it has to become an event object. An emitter with
// no standard listener then takes the same direct call it always did.
int32_t tsi_listen_shapes(const TsListener *head);

// The same four emits, for a list some of whose listeners were registered with
// `addEventListener` and take an event object rather than the arguments.
//
// `event_of` is asked for that object at most once per emit and only where a
// listener wants one, so an event nothing standard is listening for allocates
// nothing; `event_drop` gives it back afterwards. Building it is the caller's
// because what the object is differs per event, and the walk is this file's
// because its rules do not.
//
// `event_phase` opens and closes the window an event is `AT_TARGET` in, and is
// asked between listeners whether one of them stopped the walk. It is a hook
// for the same reason the other two are: this file does not know what an event
// is, and a direct call would make every emitter link the file that does.
//
// `TS_EMIT_HOOKS` is that set, spelled once.
#define TS_EMIT_HOOKS                                                         \
  void *(*event_of)(void *ctx), void (*event_drop)(void *event),              \
      int32_t (*event_phase)(void *event, int32_t what), void *ctx

void tsi_emit_at(TsListener **head, void *const *args, int32_t n,
                 TS_EMIT_HOOKS);
void tsi_emit0_at(TsListener **head, TS_EMIT_HOOKS);
void tsi_emit1_at(TsListener **head, void *arg, TS_EMIT_HOOKS);
void tsi_emit_data_at(TsListener **head, void *bytes, bool binary,
                      TS_EMIT_HOOKS);
void tsi_emit_close_at(TsListener **head, double code, void *reason,
                       TS_EMIT_HOOKS);
void tsi_emit_num_at(TsListener **head, double v, TS_EMIT_HOOKS);
void tsi_emit_bool_at(TsListener **head, bool v, TS_EMIT_HOOKS);

// Releases the list and everything on it. This is what breaks the cycle a
// listener that captured its own emitter makes: an emitter calls it when it
// reaches its terminal state rather than waiting for a count that never falls.
void tsi_listeners_free(TsListener **head);
// How many listeners a list holds, which is `listenerCount`.
int64_t tsi_listener_count(TsListener *head);

#endif
