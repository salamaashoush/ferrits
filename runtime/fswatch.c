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
// Darwin is libuv's other reading, below the Linux one: a directory through
// FSEvents and a file through the kernel's vnode events.

#if defined(__APPLE__)
#include <pthread.h>
#include <stdatomic.h>
typedef struct FsEvent FsEvent;
#endif

typedef struct TsFsWatcher {
  int32_t rc;
  int32_t kind;
  struct TsFsWatcher *next;
  int wd;
#if defined(__APPLE__)
  // What the dispatch queue has seen and the loop has not yet delivered, and
  // the completion that tells the loop so. The queue's thread touches nothing
  // counted, only this list and the flag, which is the pool's rule.
  pthread_mutex_t lock;
  FsEvent *head, *tail;
  TsWork bell;
  TsQueue *home;
  atomic_int rung;
  // The bell was posted when the watcher closed, and holds a reference until
  // it has been delivered.
  int32_t bell_holds;
  int32_t holding;
  void *queue;
  void *stream;
  void *source;
  int fd;
  // Whether the file's source has been resumed, which a source has to be
  // before it can be cancelled.
  int32_t armed;
  char *real;
  size_t real_len;
#endif
  // The watched path's last component, which an event without a name of its
  // own reports.
  char *base;
  int32_t closed;
  int32_t refd;
  TsListener *on_change;
  TsListener *on_error;
  TsListener *on_close;
} TsFsWatcher;

#if defined(__APPLE__)
void tsi_fswatcher_forget(TsFsWatcher *w);
#endif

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
#if defined(__APPLE__)
  tsi_fswatcher_forget(w);
#endif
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

static void fswatch_poll_event(void *tag, int32_t what, int32_t err);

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
  static const TsPollTagOps fswatch_poll_ops = { NULL, NULL, fswatch_poll_event };
  if (want != HUB_OFF) tsi_loop_register_tag(TS_OBJ_FSWATCH_HUB, &fswatch_poll_ops);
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

static void fswatch_poll_event(void *tag, int32_t what, int32_t err) {
  (void)err;
  tsi_fswatch_ready(tag, what);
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

#elif defined(__APPLE__)
#include <dispatch/dispatch.h>
#include <dlfcn.h>
#include <stddef.h>
#include <fcntl.h>
#include <limits.h>
#include <sys/stat.h>

#include <CoreServices/CoreServices.h>

[[noreturn]] static void watch_throw(int err, const char *path) {
  const char *code;
  const char *text;
  tsi_uv_error(err ? err : EIO, &code, &text);
  char msg[4096];
  snprintf(msg, sizeof msg, "%s: %s, watch '%s'", code, text, path);
  const TsSysCall sys = {.syscall = "watch", .path = path};
  tsi_throw_system(msg, err ? err : EIO, &sys);
}

// One event the queue saw, in the words the loop hands the listener.
struct FsEvent {
  FsEvent *next;
  int rename;
  char name[];
};

// CoreServices and CoreFoundation, opened when the first directory is
// watched rather than linked, which is libuv's way too: a program that
// never watches one carries no dependency on either.
static struct {
  CFStringRef (*string)(CFAllocatorRef, const char *, CFStringEncoding);
  CFArrayRef (*array)(CFAllocatorRef, const void **, CFIndex, const CFArrayCallBacks *);
  void (*release)(CFTypeRef);
  const CFArrayCallBacks *callbacks;
  FSEventStreamRef (*create)(CFAllocatorRef, FSEventStreamCallback, FSEventStreamContext *,
                             CFArrayRef, FSEventStreamEventId, CFTimeInterval,
                             FSEventStreamCreateFlags);
  void (*set_queue)(FSEventStreamRef, dispatch_queue_t);
  Boolean (*start)(FSEventStreamRef);
  void (*stop)(FSEventStreamRef);
  void (*invalidate)(FSEventStreamRef);
  void (*stream_release)(FSEventStreamRef);
  int ok;
} cs;
static pthread_once_t cs_once = PTHREAD_ONCE_INIT;

static void cs_open(void) {
  void *cf = dlopen("/System/Library/Frameworks/CoreFoundation.framework/Versions/A/CoreFoundation", RTLD_LAZY | RTLD_LOCAL);
  void *core = dlopen("/System/Library/Frameworks/CoreServices.framework/Versions/A/CoreServices", RTLD_LAZY | RTLD_LOCAL);
  if (!cf || !core) return;
  *(void **)&cs.string = dlsym(cf, "CFStringCreateWithCString");
  *(void **)&cs.array = dlsym(cf, "CFArrayCreate");
  *(void **)&cs.release = dlsym(cf, "CFRelease");
  cs.callbacks = dlsym(cf, "kCFTypeArrayCallBacks");
  *(void **)&cs.create = dlsym(core, "FSEventStreamCreate");
  *(void **)&cs.set_queue = dlsym(core, "FSEventStreamSetDispatchQueue");
  *(void **)&cs.start = dlsym(core, "FSEventStreamStart");
  *(void **)&cs.stop = dlsym(core, "FSEventStreamStop");
  *(void **)&cs.invalidate = dlsym(core, "FSEventStreamInvalidate");
  *(void **)&cs.stream_release = dlsym(core, "FSEventStreamRelease");
  cs.ok = cs.string && cs.array && cs.release && cs.callbacks && cs.create && cs.set_queue &&
          cs.start && cs.stop && cs.invalidate && cs.stream_release;
}

// On the queue's thread: the event joins the list, and the loop is told once
// for however many arrive before it looks.
static void fs_post(TsFsWatcher *w, int rename, const char *name, size_t n) {
  FsEvent *e = malloc(sizeof *e + n + 1);
  if (!e) return;
  e->next = NULL;
  e->rename = rename;
  memcpy(e->name, name, n);
  e->name[n] = '\0';
  pthread_mutex_lock(&w->lock);
  if (w->tail) w->tail->next = e;
  else w->head = e;
  w->tail = e;
  pthread_mutex_unlock(&w->lock);
  if (!atomic_exchange(&w->rung, 1)) tsi_pool_post(w->home, &w->bell);
}

// libuv's filter and its words, from `uv__fsevents_event_cb`: an event under
// the watched directory names its entry, one deeper than an entry is not
// this watcher's, the directory itself names itself and is never a rename,
// and anything not created, removed or renamed is a change where its content
// or metadata moved or where it is not a directory.
static const FSEventStreamEventFlags fs_modified =
    kFSEventStreamEventFlagItemChangeOwner | kFSEventStreamEventFlagItemFinderInfoMod |
    kFSEventStreamEventFlagItemInodeMetaMod | kFSEventStreamEventFlagItemModified |
    kFSEventStreamEventFlagItemXattrMod;
static const FSEventStreamEventFlags fs_renamed =
    kFSEventStreamEventFlagItemCreated | kFSEventStreamEventFlagItemRemoved |
    kFSEventStreamEventFlagItemRenamed;
static const FSEventStreamEventFlags fs_system =
    kFSEventStreamEventFlagUserDropped | kFSEventStreamEventFlagKernelDropped |
    kFSEventStreamEventFlagEventIdsWrapped | kFSEventStreamEventFlagHistoryDone |
    kFSEventStreamEventFlagMount | kFSEventStreamEventFlagUnmount |
    kFSEventStreamEventFlagRootChanged;

static void fs_stream_cb(ConstFSEventStreamRef stream, void *info, size_t n, void *paths,
                         const FSEventStreamEventFlags flags[], const FSEventStreamEventId ids[]) {
  (void)stream;
  (void)ids;
  TsFsWatcher *w = info;
  char **each = paths;
  for (size_t i = 0; i < n; i++) {
    FSEventStreamEventFlags f = flags[i];
    if (f & fs_system) continue;
    const char *path = each[i];
    size_t len = strlen(path);
    if (len < w->real_len || memcmp(path, w->real, w->real_len) != 0) continue;
    if (len != w->real_len && w->real_len > 1 && path[w->real_len] != '/') continue;
    const char *name;
    size_t name_len;
    if (len == w->real_len) {
      const char *slash = strrchr(w->real, '/');
      name = slash ? slash + 1 : w->real;
      name_len = strlen(name);
      f &= ~fs_renamed;
    } else {
      name = path + w->real_len + (w->real_len > 1 ? 1 : 0);
      name_len = strlen(name);
      if (strchr(name + 1, '/')) continue;
    }
    int rename = 1;
    if (!(f & fs_renamed) && ((f & fs_modified) || !(f & kFSEventStreamEventFlagItemIsDir))) rename = 0;
    fs_post(w, rename, name, name_len);
  }
}

// On the queue's thread: libuv's kqueue reading, a content or attribute
// change being `change` and anything else `rename`, named by the path the
// descriptor has now.
static void fs_vnode_cb(void *ctx) {
  TsFsWatcher *w = ctx;
  unsigned long what = dispatch_source_get_data(w->source);
  char path[PATH_MAX];
  const char *name = w->base;
  if (fcntl(w->fd, F_GETPATH, path) == 0) {
    const char *slash = strrchr(path, '/');
    name = slash && slash[1] ? slash + 1 : path;
  }
  int rename = !(what & (DISPATCH_VNODE_ATTRIB | DISPATCH_VNODE_EXTEND));
  fs_post(w, rename, name, strlen(name));
}

// On the loop's thread: everything the queue has seen, to the listeners.
static void fs_ring(TsWork *work) {
  TsFsWatcher *w = (TsFsWatcher *)(void *)((char *)work - offsetof(TsFsWatcher, bell));
  atomic_store(&w->rung, 0);
  pthread_mutex_lock(&w->lock);
  FsEvent *e = w->head;
  w->head = w->tail = NULL;
  pthread_mutex_unlock(&w->lock);
  ts_fswatcher_dup(w);
  while (e) {
    FsEvent *next = e->next;
    if (!w->closed && tsi_listening(w->on_change)) {
      TsString *kind = ts_str_new_lit(e->rename ? "rename" : "change");
      TsString *name = ts_str_new_lit(e->name);
      void *args[2] = {kind, name};
      tsi_emit(&w->on_change, args, 2);
      ts_str_drop(kind);
      ts_str_drop(name);
    }
    free(e);
    e = next;
  }
  if (w->bell_holds) {
    w->bell_holds = 0;
    ts_fswatcher_drop(w);
  }
  ts_fswatcher_drop(w);
}

static void fs_hold(TsFsWatcher *w) {
  int want = w->refd && !w->closed;
  if (want == w->holding) return;
  tsi_pool_hold(w->home, want ? 1 : -1);
  w->holding = want;
}

static void fs_noop(void *ctx) { (void)ctx; }

// The kernel's source is armed when the loop next turns rather than here,
// which is when libuv registers its kqueue filter: a write the program makes
// before it yields is one node never reports.
static void fs_arm(void *ctx) {
  TsFsWatcher *w = ctx;
  if (w->closed || !w->source) return;
  w->armed = 1;
  dispatch_resume(w->source);
}

static void fs_arm_release(void *ctx) { ts_fswatcher_drop(ctx); }

// The resources of a watcher that is going, freed once nothing can call back.
void tsi_fswatcher_forget(TsFsWatcher *w) {
  FsEvent *e = w->head;
  while (e) {
    FsEvent *next = e->next;
    free(e);
    e = next;
  }
  w->head = w->tail = NULL;
  pthread_mutex_destroy(&w->lock);
  free(w->real);
  w->real = NULL;
}

static void fs_stop(TsFsWatcher *w) {
  if (w->stream) {
    cs.stop(w->stream);
    cs.invalidate(w->stream);
    cs.stream_release(w->stream);
    w->stream = NULL;
  }
  if (w->source) {
    dispatch_source_t src = w->source;
    w->source = NULL;
    dispatch_source_cancel(src);
    // A source that was never resumed is still suspended, and releasing one
    // of those is a libdispatch error rather than a cancellation.
    if (!w->armed) dispatch_resume(src);
    dispatch_release(src);
  }
  if (w->queue) {
    // Nothing the queue already holds runs after this, so the watcher is the
    // loop's alone from here.
    dispatch_sync_f(w->queue, NULL, fs_noop);
    dispatch_release(w->queue);
    w->queue = NULL;
  }
  if (w->fd >= 0) {
    close(w->fd);
    w->fd = -1;
  }
}

static void fswatcher_closed(void *ctx) {
  TsFsWatcher *w = ctx;
  tsi_emit0(&w->on_close);
  tsi_listeners_free(&w->on_change);
  tsi_listeners_free(&w->on_error);
  tsi_listeners_free(&w->on_close);
}

static void fswatcher_release(void *ctx) { ts_fswatcher_drop(ctx); }

void ts_fswatcher_close(TsFsWatcher *w) {
  if (!w || w->closed) return;
  w->closed = 1;
  fs_stop(w);
  fs_hold(w);
  if (atomic_load(&w->rung)) {
    ts_fswatcher_dup(w);
    w->bell_holds = 1;
  }
  // The reference the watch kept becomes the tick's, as on Linux.
  tsi_defer_tick(fswatcher_closed, w, fswatcher_release);
}

void ts_fswatcher_ref(TsFsWatcher *w) {
  if (!w || w->closed) return;
  w->refd = 1;
  fs_hold(w);
}

void ts_fswatcher_unref(TsFsWatcher *w) {
  if (!w || w->closed) return;
  w->refd = 0;
  fs_hold(w);
}

TsFsWatcher *ts_fs_watch(TsString *path, int32_t persistent, void *cb) {
  const char *p = tsi_cstr(path);
  struct stat st;
  if (stat(p, &st) != 0) watch_throw(errno, p);
  TsQueue *home = tsi_loop_queue();
  if (!home) watch_throw(EIO, p);
  int dir = S_ISDIR(st.st_mode);
  char real[PATH_MAX];
  int fd = -1;
  if (dir) {
    pthread_once(&cs_once, cs_open);
    if (!cs.ok) watch_throw(ENOSYS, p);
    if (!realpath(p, real)) watch_throw(errno, p);
  } else {
    fd = open(p, O_EVTONLY | O_CLOEXEC);
    if (fd < 0) watch_throw(errno, p);
  }
  TsFsWatcher *w = ts_alloc((int64_t)sizeof(TsFsWatcher));
  memset(w, 0, sizeof *w);
  w->rc = 1;
  w->kind = TS_OBJ_FSWATCHER;
  w->fd = fd;
  w->home = home;
  w->bell.done = fs_ring;
  pthread_mutex_init(&w->lock, NULL);
  const char *slash = strrchr(p, '/');
  w->base = strdup(slash && slash[1] ? slash + 1 : p);
  w->refd = persistent != 0;
  if (cb) tsi_listen(&w->on_change, cb, TS_LISTEN_ON);
  dispatch_queue_t q = dispatch_queue_create("ferrits.fs.watch", DISPATCH_QUEUE_SERIAL);
  w->queue = q;
  if (dir) {
    w->real = strdup(real);
    w->real_len = strlen(real);
    CFStringRef s = cs.string(NULL, real, kCFStringEncodingUTF8);
    const void *one[1] = {s};
    CFArrayRef paths = cs.array(NULL, one, 1, cs.callbacks);
    FSEventStreamContext context = {0, w, NULL, NULL, NULL};
    // libuv's: a callback as soon as an event comes rather than at the end of
    // the latency, and an event per file rather than per directory.
    FSEventStreamRef stream = cs.create(NULL, fs_stream_cb, &context, paths, kFSEventStreamEventIdSinceNow,
                                        0.05, kFSEventStreamCreateFlagNoDefer | kFSEventStreamCreateFlagFileEvents);
    cs.release(paths);
    cs.release(s);
    w->stream = stream;
    cs.set_queue(stream, q);
    if (!cs.start(stream)) {
      fs_stop(w);
      ts_fswatcher_drop(w);
      watch_throw(EIO, p);
    }
  } else {
    dispatch_source_t src = dispatch_source_create(
        DISPATCH_SOURCE_TYPE_VNODE, (uintptr_t)fd,
        DISPATCH_VNODE_ATTRIB | DISPATCH_VNODE_WRITE | DISPATCH_VNODE_RENAME | DISPATCH_VNODE_DELETE |
            DISPATCH_VNODE_EXTEND | DISPATCH_VNODE_REVOKE,
        q);
    w->source = src;
    dispatch_set_context(src, w);
    dispatch_source_set_event_handler_f(src, fs_vnode_cb);
    ts_fswatcher_dup(w);
    tsi_defer_tick(fs_arm, w, fs_arm_release);
  }
  // The watch's own reference, given back by `close`.
  ts_fswatcher_dup(w);
  fs_hold(w);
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
                  "fs.watch has no file notification interface to read on this "
                  "platform: node's is inotify on Linux and FSEvents and kqueue "
                  "on Darwin");
}

#endif
