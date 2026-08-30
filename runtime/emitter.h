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

typedef struct TsListener TsListener;

// Which of the three a registration is. The compiler passes it, so `on`,
// `once` and `off` are one helper per event rather than three.
enum { TS_LISTEN_ON = 0, TS_LISTEN_ONCE = 1, TS_LISTEN_OFF = 2 };

// `on`, `once` or `off` against one event's list.
void tsi_listen(TsListener **head, void *cb, int32_t mode);

// Every listener on the list, in order.
//
// `n` is how many arguments the event hands over, which is a property of the
// event and is fixed: `close` takes none, `data` takes a chunk, and `message`
// takes a datagram and where it came from. A closure is called through a
// pointer, so the count has to be the one the type declared and not the one
// the source happened to write; `infer.rs` pads a lambda's parameters for
// exactly that reason.
void tsi_emit(TsListener **head, void *const *args, int32_t n);

// The two shapes that are not worth an array at the call.
void tsi_emit0(TsListener **head);
void tsi_emit1(TsListener **head, void *arg);

// Whether anything is listening, which is what an emitter asks before it
// builds the value it would otherwise hand over.
int tsi_listening(const TsListener *head);

// Releases the list and everything on it. This is what breaks the cycle a
// listener that captured its own emitter makes: an emitter calls it when it
// reaches its terminal state rather than waiting for a count that never falls.
void tsi_listeners_free(TsListener **head);

#endif
