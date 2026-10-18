// `fs.watch`: a path watched through the kernel rather than polled.
//
// A unit of its own because a WebAssembly build has no file notification
// interface at all, and `units.rs` refuses a program that reaches a unit the
// target leaves out by name, while compiling.
#include "async.h"
#include "emitter.h"
#include "except.h"
#include "fs.h"
#include "poll.h"
#include "rt.h"
#include "text.h"

#include <errno.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

// A notification rather than a poll: `inotify` here, which is what libuv uses
// on Linux, with libuv's own reading of it. One `inotify` descriptor per loop
// rather than one per watcher, because the kernel caps instances at 128 a user
// by default and a watch over a project's directories would pass that, and
// one kernel watch per inode however many watchers share it, because
// `inotify_add_watch` answers the same descriptor for the same inode.
//
// What an event is called is libuv's rule and then node's: an attribute or a
// content change is `change`, and anything else on the event, including the
// `IN_IGNORED` that follows a watched path going away, makes it `rename`. The
// name is the entry's where the kernel gives one, and the watched path's own
// last component where it does not, which is a file watched directly.
//
// Darwin's libuv watches a directory through FSEvents and a file through
// kqueue, and neither is built: a watch there throws naming it rather than
// answering a watcher that reports differently from node's.

typedef struct TsFsWatcher {
  int32_t rc;
  int32_t kind;
  struct TsFsWatcher *next;
  int wd;
  // The watched path's last component, which an event without a name of its
  // own reports.
  char *base;
  int32_t closed;
  int32_t refd;
  TsListener *on_change;
  TsListener *on_error;
  TsListener *on_close;
} TsFsWatcher;

void ts_fswatcher_dup(void *p) {
  TsFsWatcher *w = p;
  if (!w || w->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (w->rc < 0) rc_fail("dup of an FSWatcher whose count is already negative", w);
  if (w->kind != TS_OBJ_FSWATCHER)
    rc_fail("dup of an FSWatcher with a corrupt kind, probably already freed", w);
#endif
  w->rc++;
}

void ts_fswatcher_drop(void *p) {
  TsFsWatcher *w = p;
  if (!w || w->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (w->rc < 0) rc_fail("drop of an FSWatcher whose count is already negative", w);
  if (w->kind != TS_OBJ_FSWATCHER)
    rc_fail("drop of an FSWatcher with a corrupt kind, probably already freed", w);
#endif
  if (--w->rc > 0) return;
  tsi_listeners_free(&w->on_change);
  tsi_listeners_free(&w->on_error);
  tsi_listeners_free(&w->on_close);
  free(w->base);
  ts_free(w, (int64_t)sizeof(TsFsWatcher));
}

TS_ELEM_OPS(ts_elem_fswatcher, void, ts_fswatcher_dup, ts_fswatcher_drop);

#define TS_FSWATCHER_ON(name, field)                                         \
  void name(void *w, void *cb, double mode, const TsElemOps *ops) {         \
    (void)ops;                                                               \
    tsi_listen(&((TsFsWatcher *)w)->field, cb, (int32_t)mode);               \
  }
TS_FSWATCHER_ON(ts_fswatcher_on_change, on_change)
TS_FSWATCHER_ON(ts_fswatcher_on_error, on_error)
TS_FSWATCHER_ON(ts_fswatcher_on_close, on_close)

#if defined(__linux__)
#include <sys/inotify.h>

// Node's wording for a path it cannot watch, `ENOENT: no such file or
// directory, watch 'x'`, with the code, the syscall and the path on the error.
[[noreturn]] static void watch_throw(int err, const char *path) {
  const char *code;
  const char *text;
  tsi_uv_error(err ? err : EIO, &code, &text);
  char msg[4096];
  snprintf(msg, sizeof msg, "%s: %s, watch '%s'", code, text, path);
  const TsSysCall sys = {.syscall = "watch", .path = path};
  tsi_throw_system(msg, err ? err : EIO, &sys);
}

// The loop's one `inotify` descriptor and the watchers open over it, in the
// order they were made, which is the order an event reaches them. The hub is
// the tag the loop hands an event back with, and it is persistent, so the
// loop's routing counts nothing for it. Each open watcher is held by the list:
// node keeps a watcher reporting after the program has let go of it, until
// `close`.
typedef struct {
  int32_t rc;
  int32_t kind;
  int fd;
  // How the descriptor is registered: not at all, keeping the loop up, or
  // waking it without keeping it up, which is every watcher `unref`ed.
  int32_t mode;
  TsFsWatcher *open;
} FsWatchHub;

enum { HUB_OFF, HUB_STRONG, HUB_WEAK };

static _Thread_local FsWatchHub fs_hub = {TS_RC_PERSISTENT, TS_OBJ_FSWATCH_HUB, -1, HUB_OFF, NULL};

static void hub_sync(void) {
  int want = HUB_OFF;
  for (TsFsWatcher *w = fs_hub.open; w; w = w->next) {
    if (w->refd) {
      want = HUB_STRONG;
      break;
    }
    want = HUB_WEAK;
  }
  if (want == fs_hub.mode || fs_hub.fd < 0) return;
  if (fs_hub.mode == HUB_STRONG) tsi_loop_watch(fs_hub.fd, TS_POLL_READ, 0, &fs_hub);
  if (fs_hub.mode == HUB_WEAK) tsi_loop_watch_weak(fs_hub.fd, TS_POLL_READ, 0, &fs_hub);
  fs_hub.mode = HUB_OFF;
  int ok = 1;
  if (want == HUB_STRONG) ok = tsi_loop_watch(fs_hub.fd, 0, TS_POLL_READ, &fs_hub);
  if (want == HUB_WEAK) ok = tsi_loop_watch_weak(fs_hub.fd, 0, TS_POLL_READ, &fs_hub);
  if (ok) fs_hub.mode = want;
}

// One event, to every open watcher over its descriptor.
static void hub_event(const struct inotify_event *e, const char *named) {
  const char *type = (e->mask & ~(uint32_t)(IN_ATTRIB | IN_MODIFY)) ? "rename" : "change";
  // Each watcher is held across its listeners, any of which may close it or
  // another, and the walk takes its next link only once that is settled.
  int n = 0;
  for (TsFsWatcher *w = fs_hub.open; w; w = w->next) n += w->wd == e->wd;
  if (!n) return;
  TsFsWatcher *few[16];
  TsFsWatcher **held = n <= 16 ? few : malloc((size_t)n * sizeof *held);
  if (!held) trap("out of memory delivering a file system event");
  n = 0;
  for (TsFsWatcher *w = fs_hub.open; w; w = w->next) {
    if (w->wd != e->wd) continue;
    ts_fswatcher_dup(w);
    held[n++] = w;
  }
  for (int i = 0; i < n; i++) {
    TsFsWatcher *w = held[i];
    if (!w->closed && tsi_listening(w->on_change)) {
      TsString *kind = ts_str_new_lit(type);
      TsString *name = ts_str_new_lit(e->len ? named : w->base);
      void *args[2] = {kind, name};
      tsi_emit(&w->on_change, args, 2);
      ts_str_drop(kind);
      ts_str_drop(name);
    }
    ts_fswatcher_drop(w);
  }
  if (held != few) free(held);
}

void tsi_fswatch_ready(void *tag, int32_t what) {
  (void)tag;
  (void)what;
  _Alignas(struct inotify_event) char buf[16384];
  for (;;) {
    ssize_t got = read(fs_hub.fd, buf, sizeof buf);
    if (got < 0 && errno == EINTR) continue;
    if (got <= 0) return;
    // Copied out rather than cast, since a record's name runs on to whatever
    // length the kernel padded it to and the next one starts after that.
    for (char *at = buf; at + sizeof(struct inotify_event) <= buf + got;) {
      struct inotify_event e;
      memcpy(&e, at, sizeof e);
      hub_event(&e, at + sizeof e);
      at += sizeof e + e.len;
    }
  }
}

static int hub_ready(void) {
  if (fs_hub.fd >= 0) return 1;
  fs_hub.fd = inotify_init1(IN_NONBLOCK | IN_CLOEXEC);
  return fs_hub.fd >= 0;
}

static void hub_unlink(TsFsWatcher *w) {
  for (TsFsWatcher **at = &fs_hub.open; *at; at = &(*at)->next) {
    if (*at != w) continue;
    *at = w->next;
    w->next = NULL;
    break;
  }
  int shared = 0;
  for (TsFsWatcher *o = fs_hub.open; o; o = o->next) shared |= o->wd == w->wd;
  if (!shared) inotify_rm_watch(fs_hub.fd, w->wd);
  hub_sync();
}

static void fswatcher_closed(void *ctx) {
  TsFsWatcher *w = ctx;
  tsi_emit0(&w->on_close);
  tsi_listeners_free(&w->on_change);
  tsi_listeners_free(&w->on_error);
  tsi_listeners_free(&w->on_close);
}

static void fswatcher_release(void *ctx) { ts_fswatcher_drop(ctx); }

// `close` stops the events at once and says so on the next tick, which is
// node's order: a program that closes and then logs sees its own line first.
void ts_fswatcher_close(TsFsWatcher *w) {
  if (!w || w->closed) return;
  w->closed = 1;
  // The list's reference becomes the tick's.
  hub_unlink(w);
  tsi_defer_tick(fswatcher_closed, w, fswatcher_release);
}

void ts_fswatcher_ref(TsFsWatcher *w) {
  if (!w || w->closed) return;
  w->refd = 1;
  hub_sync();
}

void ts_fswatcher_unref(TsFsWatcher *w) {
  if (!w || w->closed) return;
  w->refd = 0;
  hub_sync();
}

TsFsWatcher *ts_fs_watch(TsString *path, int32_t persistent, void *cb) {
  const char *p = tsi_cstr(path);
  if (!hub_ready()) watch_throw(errno, p);
  const uint32_t mask = IN_ATTRIB | IN_CREATE | IN_MODIFY | IN_DELETE |
                        IN_DELETE_SELF | IN_MOVE_SELF | IN_MOVED_FROM |
                        IN_MOVED_TO;
  int wd = inotify_add_watch(fs_hub.fd, p, mask);
  if (wd < 0) watch_throw(errno, p);
  TsFsWatcher *w = ts_alloc((int64_t)sizeof(TsFsWatcher));
  memset(w, 0, sizeof *w);
  w->rc = 1;
  w->kind = TS_OBJ_FSWATCHER;
  w->wd = wd;
  const char *slash = strrchr(p, '/');
  w->base = strdup(slash && slash[1] ? slash + 1 : p);
  w->refd = persistent != 0;
  if (cb) tsi_listen(&w->on_change, cb, TS_LISTEN_ON);
  // The list's own reference, given back by `close`.
  ts_fswatcher_dup(w);
  TsFsWatcher **tail = &fs_hub.open;
  while (*tail) tail = &(*tail)->next;
  *tail = w;
  hub_sync();
  return w;
}

#else

void ts_fswatcher_close(TsFsWatcher *w) { (void)w; }
void ts_fswatcher_ref(TsFsWatcher *w) { (void)w; }
void ts_fswatcher_unref(TsFsWatcher *w) { (void)w; }

TsFsWatcher *ts_fs_watch(TsString *path, int32_t persistent, void *cb) {
  (void)path;
  (void)persistent;
  (void)cb;
  tsi_throw_named("Error",
                  "fs.watch is built over inotify, on Linux alone: Darwin's "
                  "node watches a directory through FSEvents and a file "
                  "through kqueue, and neither is built here");
}

#endif
