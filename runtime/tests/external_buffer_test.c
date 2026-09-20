#include "../arraybuffer.h"
#include "../collections.h"
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

typedef void *(*CloneFn)(void *, void *);
void *ts_copy_value(void *value, CloneFn clone, void *transfers);
void *ts_clone_buffer(void *value, void *memo);

#define REQUIRE(condition) do { \
  if (!(condition)) { \
    fprintf(stderr, "%s:%d: %s failed\n", __FILE__, __LINE__, #condition); \
    abort(); \
  } \
} while (0)

static const char key;

typedef struct {
  TsBuffer *buffer;
  TsArray *first;
  TsArray *second;
  char *storage;
  int calls;
  bool reenter;
} Owner;

static void finalized(void *context) {
  Owner *owner = context;
  REQUIRE(owner->calls++ == 0);
  REQUIRE(ts_buffer_detached(owner->buffer));
  REQUIRE(ts_buffer_byte_length(owner->buffer) == 0);
  REQUIRE(ts_buffer_max_byte_length(owner->buffer) == 0);
  REQUIRE(owner->buffer->data && owner->buffer->data != owner->storage);
  REQUIRE(owner->buffer->external_drop == NULL && owner->buffer->external_context == NULL);
  TsArray *views[] = {owner->first, owner->second};
  for (size_t i = 0; i < sizeof(views) / sizeof(views[0]); i++) {
    if (!views[i]) continue;
    REQUIRE(views[i]->len == 0 && views[i]->cap == 0);
    REQUIRE(views[i]->data == owner->buffer->data);
  }
  if (owner->reenter) {
    tsi_buffer_detach(owner->buffer, &key);
    ts_array_drop(owner->first);
    ts_array_drop(owner->second);
    owner->first = NULL;
    owner->second = NULL;
    ts_buffer_drop(owner->buffer);
    owner->buffer = NULL;
  }
}

static void live_views_and_copy(void) {
  uint64_t before = ts_stats_live();
  char bytes[] = {1, 2, 3, 4};
  Owner owner = {.storage = bytes};
  TsBuffer *buffer = tsi_buffer_external(bytes, sizeof(bytes), finalized, &owner, &key);
  owner.buffer = buffer;
  owner.first = ts_buffer_view(buffer, 1, 0, 0, 0);
  owner.second = ts_buffer_view(buffer, 1, 1, 2, 1);
  REQUIRE(!ts_buffer_resizable(buffer) && !ts_buffer_detached(buffer));
  REQUIRE(ts_buffer_byte_length(buffer) == 4 && ts_buffer_max_byte_length(buffer) == 4);
  bytes[1] = 12;
  REQUIRE(owner.second->data[0] == 12);
  owner.first->data[3] = 25;
  REQUIRE(bytes[3] == 25);
  TsBuffer *copy = ts_copy_value(buffer, ts_clone_buffer, NULL);
  REQUIRE(copy != buffer && copy->data != bytes && !copy->detach_key && !copy->external);
  REQUIRE(memcmp(copy->data, bytes, sizeof(bytes)) == 0);
  copy->data[0] = 99;
  REQUIRE(bytes[0] == 1 && !ts_buffer_detached(buffer));
  ts_buffer_drop(copy);
  tsi_buffer_detach(buffer, &key);
  REQUIRE(owner.calls == 1 && bytes[1] == 12 && bytes[3] == 25);
  tsi_buffer_detach(buffer, &key);
  ts_array_drop(owner.first);
  ts_array_drop(owner.second);
  ts_buffer_drop(buffer);
  REQUIRE(owner.calls == 1 && ts_stats_live() == before);
}

static void last_drop_and_empty(void) {
  uint64_t before = ts_stats_live();
  char bytes[] = {7, 8};
  Owner owner = {.storage = bytes};
  owner.buffer = tsi_buffer_external(bytes, sizeof(bytes), finalized, &owner, &key);
  TsArray *view = ts_buffer_view(owner.buffer, 1, 0, 0, 0);
  ts_buffer_drop(owner.buffer);
  REQUIRE(owner.calls == 0 && view->data[1] == 8);
  ts_array_drop(view);
  REQUIRE(owner.calls == 1 && bytes[0] == 7 && bytes[1] == 8);
  Owner empty = {0};
  empty.buffer = tsi_buffer_external(NULL, 0, finalized, &empty, &key);
  REQUIRE(empty.buffer->data && !ts_buffer_detached(empty.buffer));
  REQUIRE(ts_buffer_byte_length(empty.buffer) == 0);
  ts_buffer_drop(empty.buffer);
  REQUIRE(empty.calls == 1);
  TsBuffer *borrowed = tsi_buffer_external(bytes, sizeof(bytes), NULL, NULL, NULL);
  ts_buffer_drop(borrowed);
  REQUIRE(bytes[0] == 7 && bytes[1] == 8 && ts_stats_live() == before);
}

static void unkeyed_handover(void) {
  uint64_t before = ts_stats_live();
  char bytes[] = {3, 5, 7};
  Owner owner = {.storage = bytes};
  owner.buffer = tsi_buffer_external(bytes, sizeof(bytes), finalized, &owner, NULL);
  TsBuffer *moved = tsi_buffer_hand_over(owner.buffer);
  REQUIRE(owner.calls == 1 && ts_buffer_detached(owner.buffer));
  REQUIRE(moved->data != bytes && !moved->external && !moved->detach_key);
  REQUIRE(memcmp(moved->data, bytes, sizeof(bytes)) == 0);
  moved->data[1] = 42;
  REQUIRE(bytes[1] == 5);
  ts_buffer_drop(owner.buffer);
  ts_buffer_drop(moved);
  REQUIRE(owner.calls == 1 && ts_stats_live() == before);
}

static void reentrant_finalizer(void) {
  uint64_t before = ts_stats_live();
  char bytes[] = {4, 6, 8, 10};
  Owner owner = {.storage = bytes, .reenter = true};
  owner.buffer = tsi_buffer_external(bytes, sizeof(bytes), finalized, &owner, &key);
  owner.first = ts_buffer_view(owner.buffer, 1, 0, 0, 0);
  owner.second = ts_buffer_view(owner.buffer, 1, 2, 2, 1);
  tsi_buffer_detach(owner.buffer, &key);
  REQUIRE(owner.calls == 1 && !owner.buffer && !owner.first && !owner.second);
  REQUIRE(bytes[0] == 4 && bytes[3] == 10 && ts_stats_live() == before);
}

int main(void) {
  live_views_and_copy();
  last_drop_and_empty();
  unkeyed_handover();
  reentrant_finalizer();
  puts("external buffers: ok");
  return 0;
}
