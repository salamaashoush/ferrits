// `node:diagnostics_channel`, which is a named publish/subscribe with nothing
// on the fast path but a null check.
//
// A channel is a listener list under a name. `runtime/emitter.c` already owns
// the lists and every rule about them -- registration order, `off` by function
// identity, a listener that removes another while the walk is in progress --
// so this holds a name, a head and nothing else. Writing a second list here is
// how those rules stop agreeing.
//
// Channels are interned by name and never freed, which is what makes
// `channel("x") === channel("x")` true the way it is in node. Node holds its
// registry weakly and this does not, so a program that makes a channel per
// request keeps one per distinct name; that is written down in `ROADMAP.md`
// rather than left to be discovered.
#include "collections.h"
#include "emitter.h"
#include "rt.h"
#include "text.h"

#include <string.h>

typedef struct TsChannel {
  int32_t rc;
  int32_t kind;
  TsString *name;
  TsListener *subs;
} TsChannel;

// The five channels a tracing channel is, which node names `${name}:start`
// and so on. It holds them rather than making them on demand so that
// `channels.start === channels.start` is true.
typedef struct TsTracing {
  int32_t rc;
  int32_t kind;
  TsChannel *start;
  TsChannel *end;
  TsChannel *async_start;
  TsChannel *async_end;
  TsChannel *error;
} TsTracing;

// Name to channel, made once and persistent. A `TsMap` rather than a list
// because a framework asks for the same handful of names at startup and then
// never again, and the map is what makes the second ask the same object.
static TsMap *registry;

void ts_channel_dup(void *p) {
  TsChannel *c = p;
  if (!c || c->rc == TS_RC_PERSISTENT) return;
  c->rc++;
}

void ts_channel_drop(void *p) {
  TsChannel *c = p;
  if (!c || c->rc == TS_RC_PERSISTENT) return;
  c->rc--;
}

TS_ELEM_OPS(ts_elem_channel, void, ts_channel_dup, ts_channel_drop);

static TsChannel *channel_for(TsString *name) {
  if (!registry) {
    registry = ts_map_new(1, NULL, &ts_elem_channel);
    tsi_map_persist(registry);
  }
  uint64_t *slot = ts_map_slot(registry, 0, name);
  if (slot) {
    TsChannel *found;
    memcpy(&found, slot, 8);
    return found;
  }
  TsChannel *c = ts_alloc((int64_t)sizeof(TsChannel));
  c->rc = TS_RC_PERSISTENT;
  c->kind = TS_OBJ_CHANNEL;
  ts_str_dup(name);
  c->name = name;
  c->subs = NULL;
  slot = ts_map_insert(registry, 0, name);
  memcpy(slot, &c, 8);
  return c;
}

void *ts_channel_get(TsString *name) { return channel_for(name); }

TsString *ts_channel_name(TsChannel *c) {
  ts_str_dup(c->name);
  return c->name;
}

int32_t ts_channel_has_subscribers(TsChannel *c) { return tsi_listening(c->subs) ? 1 : 0; }

// The message and the channel's name, which is what node hands a subscriber.
// Nothing is built when nobody is listening, which is the whole reason
// `hasSubscribers` is on the surface at all.
void ts_channel_publish(TsChannel *c, void *message) {
  if (!tsi_listening(c->subs)) return;
  void *args[2];
  args[0] = message;
  args[1] = c->name;
  tsi_emit(&c->subs, args, 2);
}

// Answers whether an unsubscribe removed anything, which is what node's
// `channel.unsubscribe` reports; a subscribe always answers one and the
// member that spells it declares no result.
int32_t ts_channel_subscribe(TsChannel *c, void *cb, int32_t mode) {
  return tsi_listen(&c->subs, cb, mode);
}

// The module's own three, which are the same operations reached by name
// rather than through a channel the program is holding.
int32_t ts_dc_subscribe(TsString *name, void *cb, int32_t mode) {
  return ts_channel_subscribe(channel_for(name), cb, mode);
}

int32_t ts_dc_has_subscribers(TsString *name) {
  return ts_channel_has_subscribers(channel_for(name));
}

void ts_tracing_dup(void *p) {
  TsTracing *t = p;
  if (!t || t->rc == TS_RC_PERSISTENT) return;
  t->rc++;
}

void ts_tracing_drop(void *p) {
  TsTracing *t = p;
  if (!t || t->rc == TS_RC_PERSISTENT) return;
  if (--t->rc > 0) return;
  // The five it holds are the registry's and outlive it, so there is nothing
  // to give back but the object itself.
  ts_free(t, (int64_t)sizeof(TsTracing));
}

TS_ELEM_OPS(ts_elem_tracing, void, ts_tracing_dup, ts_tracing_drop);

// The name node gives one of the five: `tracing:` in front and the phase
// behind, both of them read off node rather than assumed.
static TsChannel *suffixed(TsString *name, const char *suffix) {
  // Both literals are held rather than written into the call: a runtime helper
  // borrows its arguments, so `ts_str_concat(ts_str_new_lit(...), name)` made
  // a string nobody ever released. Ten of them per `tracingChannel`, which is
  // what `examples/leaks/diagnostics_channel.ts` found.
  TsString *head = ts_str_new_lit("tracing:");
  TsString *tail = ts_str_new_lit(suffix);
  TsString *pre = ts_str_concat(head, name);
  TsString *full = ts_str_concat(pre, tail);
  // `channel_for` takes its own reference on the name it interns, so this one
  // goes back either way.
  TsChannel *c = channel_for(full);
  ts_str_drop(head);
  ts_str_drop(tail);
  ts_str_drop(pre);
  ts_str_drop(full);
  return c;
}

// A fresh object each time, unlike `channel`. Node makes one too, so
// `tracingChannel("x") !== tracingChannel("x")` there while
// `tracingChannel("x").start === tracingChannel("x").start` is true: the five
// come from the interned registry and the object holding them does not.
void *ts_tracing_get(TsString *name) {
  TsTracing *t = ts_alloc((int64_t)sizeof(TsTracing));
  t->rc = 1;
  t->kind = TS_OBJ_TRACING;
  t->start = suffixed(name, ":start");
  t->end = suffixed(name, ":end");
  t->async_start = suffixed(name, ":asyncStart");
  t->async_end = suffixed(name, ":asyncEnd");
  t->error = suffixed(name, ":error");
  return t;
}

void *ts_tracing_start(TsTracing *t) { return t->start; }
void *ts_tracing_end(TsTracing *t) { return t->end; }
void *ts_tracing_async_start(TsTracing *t) { return t->async_start; }
void *ts_tracing_async_end(TsTracing *t) { return t->async_end; }
void *ts_tracing_error(TsTracing *t) { return t->error; }

// `tracingChannel.subscribe(handlers)` and its opposite: one handler per named
// sub-channel, and a name the object did not write is left alone.
//
// The answer is node's, which is not "did anything happen": unsubscribing
// `{ start, end }` where only `start` was subscribed removes `start` and
// answers false, so it is an `and` over the names written rather than an `or`.
// A subscribe has nothing to fail at and answers one.
int32_t ts_tracing_subscribe(TsTracing *t, void *start, void *end,
                             void *async_start, void *async_end, void *error,
                             int32_t mode) {
  int32_t all = 1;
  if (start) all &= ts_channel_subscribe(t->start, start, mode);
  if (end) all &= ts_channel_subscribe(t->end, end, mode);
  if (async_start) all &= ts_channel_subscribe(t->async_start, async_start, mode);
  if (async_end) all &= ts_channel_subscribe(t->async_end, async_end, mode);
  if (error) all &= ts_channel_subscribe(t->error, error, mode);
  return all;
}

// Node's answer is whether *any* of the five has a subscriber, which is what a
// caller asks before it builds a store it would otherwise throw away.
int32_t ts_tracing_has_subscribers(TsTracing *t) {
  return tsi_listening(t->start->subs) || tsi_listening(t->end->subs)
                 || tsi_listening(t->async_start->subs)
                 || tsi_listening(t->async_end->subs) || tsi_listening(t->error->subs)
             ? 1
             : 0;
}
