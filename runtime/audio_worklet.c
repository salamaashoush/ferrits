// Web Audio's `AudioWorklet`: a context's rendering thread, which runs the
// program's worklet modules and every processor they register.
//
// A worklet module is a file the program names in `audioWorklet.addModule`,
// compiled into this binary as an entry point of its own the way a worker's
// file is, so adding one is running a function rather than fetching and
// evaluating a script. Its top level runs on a thread of the context's, with
// the arena, the loop and the module bindings a worker's thread has.
//
// That thread is also where the graph renders from then on, which is Chrome's
// shape: a processor's `process` is the program's own code and runs where its
// module's bindings are. The device, the null sink and an offline render hand
// it each render and wait, which is Chrome's newer output-buffer bypass rather
// than its default FIFO: the latency is the one a context with no worklet has,
// and the wait is one handoff per device callback.
#include "audio.h"

#include "async.h"
#include "except.h"
#include "pool.h"
#include "text.h"

#include <pthread.h>
#include <stdlib.h>
#include <string.h>

// What the compiler wrote for each file `addModule` names: the key a running
// program looks the module up by, its top level, and what lets go of the
// bindings that top level made.
typedef struct {
  const char *key;
  void (*entry)(void);
  void (*end)(void);
} WorkletModule;

static const WorkletModule *modules;
static int64_t nmodules;

void ts_set_worklet_modules(const void *table, int64_t count) {
  modules = table;
  nmodules = count;
}

static const WorkletModule *module_named(TsString *key) {
  if (!key) return NULL;
  const char *k = tsi_bytes(key);
  for (int64_t i = 0; i < nmodules; i++) {
    const char *m = modules[i].key;
    if ((int64_t)strlen(m) == key->len && memcmp(m, k, (size_t)key->len) == 0) return &modules[i];
  }
  return NULL;
}

struct AudioWorklet {
  AudioEngine *e;
  pthread_t thread;
  // `queue` and the evaluated modules are under this, as is the handoff.
  pthread_mutex_t lock;
  pthread_cond_t ready_cond;
  pthread_cond_t render_cond;
  TsQueue *queue;
  bool ready;
  _Atomic bool stop;
  const WorkletModule **ran;
  int32_t nran, ran_cap;
  // Why the last module that failed did, for the promise it rejects.
  TsString *failure;
};

static _Thread_local AudioWorklet *self;

bool tsi_audio_worklet_here(const AudioWorklet *w) { return w && self == w; }

// ---- the handoff ------------------------------------------------------------------------

typedef struct {
  TsWork work;
  AudioWorklet *w;
  void (*fn)(void *);
  void *arg;
  bool done;
} RenderCall;

static void render_call(TsWork *work) {
  RenderCall *c = tsi_work_record(RenderCall, work);
  c->fn(c->arg);
  pthread_mutex_lock(&c->w->lock);
  c->done = true;
  pthread_cond_broadcast(&c->w->render_cond);
  pthread_mutex_unlock(&c->w->lock);
}

// `fn(arg)` on the worklet's thread, waited for. Posted under the lock the
// thread clears `queue` under before its loop goes, so a render never reaches
// a loop that has gone; one that finds it gone runs where it is, which is
// only while the context is being let go.
static void worklet_call(AudioWorklet *w, void (*fn)(void *), void *arg) {
  if (self == w) {
    fn(arg);
    return;
  }
  RenderCall c = {.work = {.done = render_call}, .w = w, .fn = fn, .arg = arg};
  pthread_mutex_lock(&w->lock);
  if (!w->queue) {
    pthread_mutex_unlock(&w->lock);
    fn(arg);
    return;
  }
  tsi_pool_post(w->queue, &c.work);
  while (!c.done) pthread_cond_wait(&w->render_cond, &w->lock);
  pthread_mutex_unlock(&w->lock);
}

// ---- the thread -------------------------------------------------------------------------

// A throw nothing in the worklet caught, which a page reports to its console
// and carries on from: the global scope outlives it.
static void worklet_uncaught(void *exc, const TsElemOps *ops, int32_t rejection) {
  tsi_print_uncaught(exc, ops, rejection);
  if (exc && ops && ops->drop) ops->drop(exc);
}

// A compiled module's top level or its end, through the guard.
static void call_void(void *arg) { (*(void (**)(void))arg)(); }

static void *worklet_main(void *arg) {
  AudioWorklet *w = arg;
  tsi_arena_adopt();
  tsi_loop_claim();
  self = w;
  tsi_uncaught_hook = worklet_uncaught;
  TsQueue *q = tsi_loop_queue();
  // A reason for the loop to stay up that is not a piece of work: renders and
  // modules arrive from other threads for as long as the context lives.
  if (q) tsi_pool_hold(q, 1);
  pthread_mutex_lock(&w->lock);
  w->queue = q;
  w->ready = true;
  pthread_cond_broadcast(&w->ready_cond);
  pthread_mutex_unlock(&w->lock);
  if (q) {
    while (!atomic_load_explicit(&w->stop, memory_order_acquire)) tsi_loop_turn();
    tsi_pool_hold(q, -1);
  }
  for (int32_t i = 0; i < w->nran; i++) {
    void (*end)(void) = w->ran[i]->end;
    if (tsi_guarded(call_void, &end)) tsi_uncaught_caught();
  }
  tsi_function_properties_finish();
  pthread_mutex_lock(&w->lock);
  w->queue = NULL;
  pthread_mutex_unlock(&w->lock);
  if (q) tsi_loop_retire();
  tsi_uncaught_hook = NULL;
  self = NULL;
  tsi_cycle_finish();
  tsi_arena_retire();
  return NULL;
}

static void wake(TsWork *work) { (void)work; }

static void worklet_stop(AudioEngine *e) {
  AudioWorklet *w = atomic_exchange_explicit(&e->worklet, NULL, memory_order_acq_rel);
  if (!w) return;
  atomic_store_explicit(&w->stop, true, memory_order_release);
  TsWork poke = {.done = wake};
  pthread_mutex_lock(&w->lock);
  if (w->queue) tsi_pool_post(w->queue, &poke);
  pthread_mutex_unlock(&w->lock);
  pthread_join(w->thread, NULL);
  if (w->failure) ts_str_drop(w->failure);
  free(w->ran);
  pthread_cond_destroy(&w->render_cond);
  pthread_cond_destroy(&w->ready_cond);
  pthread_mutex_destroy(&w->lock);
  free(w);
}

static AudioWorklet *worklet_start(AudioEngine *e) {
  AudioWorklet *w = atomic_load_explicit(&e->worklet, memory_order_acquire);
  if (w) return w;
  w = calloc(1, sizeof *w);
  if (!w) tsi_audio_throw("NotSupportedError", "could not start the audio worklet");
  w->e = e;
  pthread_mutex_init(&w->lock, NULL);
  pthread_cond_init(&w->ready_cond, NULL);
  pthread_cond_init(&w->render_cond, NULL);
  if (pthread_create(&w->thread, NULL, worklet_main, w) != 0) {
    pthread_cond_destroy(&w->render_cond);
    pthread_cond_destroy(&w->ready_cond);
    pthread_mutex_destroy(&w->lock);
    free(w);
    tsi_audio_throw("NotSupportedError", "could not start the audio worklet's thread");
  }
  pthread_mutex_lock(&w->lock);
  while (!w->ready) pthread_cond_wait(&w->ready_cond, &w->lock);
  bool up = w->queue != NULL;
  pthread_mutex_unlock(&w->lock);
  if (!up) {
    pthread_join(w->thread, NULL);
    free(w);
    tsi_audio_throw("NotSupportedError", "the audio worklet's thread has no loop");
  }
  tsi_audio_worklet_call = worklet_call;
  tsi_audio_worklet_stop = worklet_stop;
  atomic_store_explicit(&e->worklet, w, memory_order_release);
  return w;
}

// ---- modules ----------------------------------------------------------------------------

typedef struct {
  TsWork work;
  AudioWorklet *w;
  const WorkletModule *module;
  AudioWorkletNotice notice;
} ModuleRun;

// On the worklet's thread: the module's top level, and the promise told how
// it went through the notice every other answer from a render thread takes.
static void module_run(TsWork *work) {
  ModuleRun *r = tsi_work_record(ModuleRun, work);
  AudioWorklet *w = r->w;
  const WorkletModule *m = r->module;
  bool ran_before = false;
  for (int32_t i = 0; i < w->nran; i++) ran_before |= w->ran[i] == m;
  bool ok = true;
  // A module is evaluated once per global scope, which is the standard's
  // module map: adding one twice settles the second promise with nothing run.
  if (!ran_before) {
    void (*entry)(void) = m->entry;
    if (tsi_guarded(call_void, &entry)) {
      ok = false;
      void *exc = tsi_exc;
      const TsElemOps *ops = tsi_exc_ops;
      tsi_exc = NULL;
      tsi_exc_ops = NULL;
      void *err = tsi_error_of(exc, ops);
      TsString *text = err ? ts_error_to_str(err) : tsi_thrown_text(exc, ops);
      ts_share_str(text);
      if (exc && ops && ops->drop) ops->drop(exc);
      pthread_mutex_lock(&w->lock);
      if (w->failure) ts_str_drop(w->failure);
      w->failure = text;
      pthread_mutex_unlock(&w->lock);
    }
    if (w->nran == w->ran_cap) {
      int32_t cap = w->ran_cap ? w->ran_cap * 2 : 4;
      const WorkletModule **grown = realloc((void *)w->ran, (size_t)cap * sizeof *grown);
      if (grown) {
        w->ran = grown;
        w->ran_cap = cap;
      }
    }
    if (w->nran < w->ran_cap) w->ran[w->nran++] = m;
  }
  r->notice.ok = ok;
  tsi_audio_notice(w->e, &r->notice.notice);
}

// `audioWorklet.addModule(key)`: the module the compiler compiled under that
// key, run on the worklet's thread, starting the thread the first time. The
// answer comes back as `EVENT_WORKLET` with the id the TypeScript side keeps
// its promise under.
void ts_audio_worklet_add(TsAudioValue *context, TsString *key, double id) {
  AudioEngine *e = tsi_audio_engine_of(context);
  const WorkletModule *m = module_named(key);
  AudioWorklet *w = worklet_start(e);
  ModuleRun *r = calloc(1, sizeof *r);
  if (!r) tsi_audio_throw("NotSupportedError", "out of memory adding a module");
  r->work.done = module_run;
  r->w = w;
  r->module = m;
  r->notice.notice.kind = NOTICE_WORKLET;
  r->notice.id = id;
  r->notice.run = r;
  // Up until the answer arrives, as a decode is.
  tsi_pool_hold(e->home, 1);
  if (!m) {
    // A specifier the compiler never saw names nothing that could run.
    r->notice.ok = false;
    r->notice.missing = true;
    tsi_audio_notice(e, &r->notice.notice);
    return;
  }
  pthread_mutex_lock(&w->lock);
  tsi_pool_post(w->queue, &r->work);
  pthread_mutex_unlock(&w->lock);
}

// Why the last module that failed did, which the TypeScript side reads when
// the answer says it failed.
TsString *ts_audio_worklet_failure(TsAudioValue *context) {
  AudioEngine *e = tsi_audio_engine_of(context);
  AudioWorklet *w = atomic_load_explicit(&e->worklet, memory_order_acquire);
  TsString *out = NULL;
  if (w) {
    pthread_mutex_lock(&w->lock);
    out = w->failure;
    if (out) ts_str_dup(out);
    pthread_mutex_unlock(&w->lock);
  }
  return out ? out : ts_str_new_lit("");
}
