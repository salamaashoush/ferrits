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

#include "arraybuffer.h"
#include "async.h"
#include "clone.h"
#include "except.h"
#include "pool.h"
#include "text.h"

#include <math.h>
#include <pthread.h>
#include <stdlib.h>
#include <string.h>

// `runtime/worker.c`'s conversation, whose two ends are here a node's port on
// the main thread and its processor's on the worklet's.
void *tsi_channel_between(TsQueue *guest);
void *tsi_channel_port(void *conversation, int32_t guest);
void tsi_channel_guest_gone(void *conversation);
void tsi_channel_dup(void *conversation);
void tsi_channel_release(void *conversation);
void ts_port_drop(void *p);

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
  // The nodes whose processors this thread made, its own list.
  struct WorkletNode *nodes;
  // What the modules registered, for the main thread to read once a module
  // has been added: under `lock`.
  struct WorkletProcessor *processors;
  int32_t nprocessors;
  // Every conversation a node's port has with this thread, each held, so the
  // thread can tell all of them it has gone: under `lock`.
  void **conversations;
  int32_t nconversations, conversations_cap;
  // The conversation `audioWorklet.port` and the global scope's `port` are
  // the two ends of, made with the thread.
  void *scope;
};

static void release_processors(AudioWorklet *w);

// What the worklet's TypeScript constructs a processor with, once a module
// has registered one: `(processor, name, port)`.
static _Thread_local void *construct_fn;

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
  release_processors(w);
  if (construct_fn) {
    ts_closure_drop(construct_fn);
    construct_fn = NULL;
  }
  for (int32_t i = 0; i < w->nran; i++) {
    void (*end)(void) = w->ran[i]->end;
    if (tsi_guarded(call_void, &end)) tsi_uncaught_caught();
  }
  tsi_function_properties_finish();
  pthread_mutex_lock(&w->lock);
  w->queue = NULL;
  for (int32_t i = 0; i < w->nconversations; i++) tsi_channel_guest_gone(w->conversations[i]);
  tsi_channel_guest_gone(w->scope);
  pthread_mutex_unlock(&w->lock);
  if (q) tsi_loop_retire();
  tsi_uncaught_hook = NULL;
  self = NULL;
  tsi_cycle_finish();
  tsi_arena_retire();
  return NULL;
}

static void wake(TsWork *work) { (void)work; }

// A processor a module registered: its name and its parameters, four numbers
// each beside the name, which the main thread reads what an
// `AudioWorkletNode` of that name is made with from.
typedef struct WorkletProcessor {
  struct WorkletProcessor *next;
  char *name;
  int32_t nparams;
  char **param_names;
  double *params;
} WorkletProcessor;

static void processor_free(WorkletProcessor *p) {
  free(p->name);
  for (int32_t i = 0; i < p->nparams; i++) free(p->param_names[i]);
  free(p->param_names);
  free(p->params);
  free(p);
}


static void worklet_stop(AudioEngine *e) {
  AudioWorklet *w = atomic_exchange_explicit(&e->worklet, NULL, memory_order_acq_rel);
  if (!w) return;
  atomic_store_explicit(&w->stop, true, memory_order_release);
  TsWork poke = {.done = wake};
  pthread_mutex_lock(&w->lock);
  if (w->queue) tsi_pool_post(w->queue, &poke);
  pthread_mutex_unlock(&w->lock);
  pthread_join(w->thread, NULL);
  for (int32_t i = 0; i < w->nconversations; i++) tsi_channel_release(w->conversations[i]);
  free(w->conversations);
  tsi_channel_release(w->scope);
  for (struct WorkletProcessor *p = w->processors; p;) {
    struct WorkletProcessor *next = p->next;
    processor_free(p);
    p = next;
  }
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
  if (tsi_program_thread(&w->thread, 0, worklet_main, w) != 0) {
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
  w->scope = tsi_channel_between(w->queue);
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

// On the worklet's thread: the module's top level, and the promise told it
// ran through the notice every other answer from a render thread takes. A
// top level that throws is reported the way the scope reports any throw and
// the promise still resolves, which is Chrome's: what a worklet's promise
// answers is whether the script was fetched.
static void module_run(TsWork *work) {
  ModuleRun *r = tsi_work_record(ModuleRun, work);
  AudioWorklet *w = r->w;
  const WorkletModule *m = r->module;
  bool ran_before = false;
  for (int32_t i = 0; i < w->nran; i++) ran_before |= w->ran[i] == m;
  // A module is evaluated once per global scope, which is the standard's
  // module map: adding one twice settles the second promise with nothing run.
  if (!ran_before) {
    void (*entry)(void) = m->entry;
    if (tsi_guarded(call_void, &entry)) tsi_uncaught_caught();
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
    r->notice.missing = true;
    tsi_audio_notice(e, &r->notice.notice);
    return;
  }
  pthread_mutex_lock(&w->lock);
  tsi_pool_post(w->queue, &r->work);
  pthread_mutex_unlock(&w->lock);
}


// ---- processors -------------------------------------------------------------------------
//
// An `AudioWorkletNode` is a node of the engine's whose processor is the
// program's own object on the worklet's thread. The node's `process` runs
// there, since every render does once a context has a worklet, and calls a
// step closure the worklet's TypeScript bound: that copies the inputs and the
// parameters into the processor's arrays, calls `process`, and copies the
// outputs back, which is Chrome's `AudioWorkletProcessor::Process`.

typedef struct WorkletNode {
  // On the worklet's list of nodes, the worklet's thread's.
  struct WorkletNode *next, *prev;
  AudioWorklet *w;
  AudioNode *node;
  // The step closure, the worklet's thread's, and null until the processor
  // is made and again once it has finished.
  void *step;
  bool listed;
  bool finished;
  bool errored;
  // What `process` last answered, which keeps a processor with nothing
  // connected to its inputs alive. True until it first answers.
  bool active;
  // One input, one output and no `outputChannelCount`: the output takes the
  // input's channel count, which is Chrome's dynamic channel count.
  bool dynamic;
  int32_t *out_channels;
  // The conversation the node's port and the processor's are the two ends of.
  void *conversation;
  // What a construction or a `process` that threw said, for `processorerror`.
  TsString *error;
  AudioProcessorNotice notice;
  AudioProcessorNotice done;
  // The options the processor is constructed with, as numbers, and the
  // `parameterData` keys the last of those numbers are the values of.
  double *options;
  int32_t noptions;
  TsString **keys;
  int32_t nkeys;
} WorkletNode;

// The node whose `process` is running, for the helpers the step calls.
static _Thread_local WorkletNode *running;

static WorkletNode *worklet_node(TsAudioValue *processor) {
  if (!processor || processor->type != AUDIO_PROCESSOR || !processor->u.node)
    tsi_throw_named("TypeError", "not an AudioWorkletProcessor");
  return processor->u.node->state;
}

static void finish(WorkletNode *s) {
  if (s->step) {
    ts_closure_drop(s->step);
    s->step = NULL;
  }
  s->finished = true;
}

// A processor `process` let go of: false returned with nothing connected,
// which is Chrome's end of a node's pending activity. The main thread stops
// holding the node then, and its next render is silence.
static void retire(WorkletNode *s) {
  if (s->finished) return;
  finish(s);
  s->done.notice.kind = NOTICE_PROCESSOR_DONE;
  s->done.node = s->node->id;
  tsi_audio_notice(s->w->e, &s->done.notice);
}

static void unlist(WorkletNode *s) {
  if (!s->listed) return;
  AudioWorklet *w = s->w;
  if (s->prev) s->prev->next = s->next;
  else w->nodes = s->next;
  if (s->next) s->next->prev = s->prev;
  s->next = s->prev = NULL;
  s->listed = false;
}

static void failed(WorkletNode *s, TsString *message) {
  s->errored = true;
  ts_share_str(message);
  if (s->error) ts_str_drop(s->error);
  s->error = message;
  s->notice.notice.kind = NOTICE_PROCESSOR_ERROR;
  s->notice.node = s->node->id;
  tsi_audio_notice(s->w->e, &s->notice.notice);
}

typedef struct {
  void *step;
  double result;
} StepCall;

static void call_step(void *arg) {
  StepCall *c = arg;
  TsClosureRef *f = c->step;
  c->result = ((double (*)(void *, int64_t))f->code)(f->env, 0);
}

static bool inputs_connected(const AudioNode *node) {
  for (int32_t i = 0; i < node->inputs; i++)
    if (node->in_heads[i]) return true;
  return false;
}

static void outputs_silent(AudioNode *node, AudioEngine *e) {
  for (int32_t o = 0; o < node->outputs; o++) {
    AudioBus *bus = &node->out_bus[o];
    int32_t channels = bus->channels > 0 ? bus->channels : 1;
    bus->channels = channels;
    bus->silent = true;
    for (int32_t c = 0; c < channels; c++) bus->ch[c] = e->zeros;
  }
}

static void worklet_process(AudioNode *node, AudioEngine *e) {
  WorkletNode *s = node->state;
  bool connected = inputs_connected(node);
  if (s->step && !s->active && !connected) retire(s);
  for (int32_t o = 0; o < node->outputs; o++) {
    int32_t channels = s->out_channels[o];
    if (s->dynamic) channels = node->in_heads[0] ? node->in_bus[0].channels : 1;
    node->out_bus[o].channels = channels;
  }
  if (!s->step || s->errored) {
    outputs_silent(node, e);
    return;
  }
  const int32_t n = e->quantum;
  for (int32_t o = 0; o < node->outputs; o++) {
    AudioBus *bus = &node->out_bus[o];
    if (!tsi_audio_bus_alloc(e, bus, bus->channels)) {
      for (int32_t k = 0; k < o; k++) tsi_audio_bus_release(e, &node->out_bus[k]);
      outputs_silent(node, e);
      return;
    }
    for (int32_t c = 0; c < bus->channels; c++) memset(bus->ch[c], 0, (size_t)n * sizeof(float));
  }
  WorkletNode *was = running;
  running = s;
  StepCall call = {s->step, 0};
  bool threw = tsi_guarded(call_step, &call);
  running = was;
  if (threw) {
    void *exc = tsi_exc;
    const TsElemOps *ops = tsi_exc_ops;
    tsi_exc = NULL;
    tsi_exc_ops = NULL;
    void *err = tsi_error_of(exc, ops);
    TsString *text = err ? ts_error_to_str(err) : tsi_thrown_text(exc, ops);
    TsString *uncaught = ts_str_new_lit("Uncaught ");
    TsString *message = ts_str_concat(uncaught, text);
    ts_str_drop(uncaught);
    ts_str_drop(text);
    if (exc && ops && ops->drop) ops->drop(exc);
    failed(s, message);
    finish(s);
    // The buffers taken for this quantum go back before the outputs are
    // silence, which is what they would otherwise be lost under.
    for (int32_t o = 0; o < node->outputs; o++) tsi_audio_bus_release(e, &node->out_bus[o]);
    outputs_silent(node, e);
    return;
  }
  s->active = call.result != 0;
  if (!s->active && !connected) retire(s);
}

// Alive for as long as its processor is, which is what Chrome's infinite
// tail says: a processor may make sound with nothing at its inputs.
static double worklet_tail(AudioNode *node, AudioEngine *e) {
  (void)e;
  const WorkletNode *s = node->state;
  return s->finished ? 0 : (double)INFINITY;
}

static void worklet_gone(AudioNode *node, AudioEngine *e) {
  (void)e;
  WorkletNode *s = node->state;
  finish(s);
  unlist(s);
}

static void worklet_free(AudioNode *node) {
  WorkletNode *s = node->state;
  if (!s) return;
  if (s->error) ts_str_drop(s->error);
  if (s->conversation) tsi_channel_release(s->conversation);
  for (int32_t k = 0; k < s->nkeys; k++) ts_str_drop(s->keys[k]);
  free(s->keys);
  free(s->out_channels);
  free(s->options);
  free(s);
  node->state = NULL;
}

static const AudioNodeOps ops_worklet = {
    .process = worklet_process, .tail = worklet_tail, .free = worklet_free, .gone = worklet_gone};

// Every processor still bound when the worklet's thread is ending, let go of
// on that thread, and every port on it told its loop has gone.
static void release_processors(AudioWorklet *w) {
  for (WorkletNode *s = w->nodes; s;) {
    WorkletNode *next = s->next;
    finish(s);
    unlist(s);
    s = next;
  }
}

typedef struct {
  TsWork work;
  AudioWorklet *w;
  WorkletNode *s;
  TsString *name;
  // The node's `processorOptions`, copied on the main thread for this one,
  // whose constructor is handed the only reference.
  void *processor_options;
} Construct;

// On the worklet's thread: the processor made, by the TypeScript the modules
// registered, and bound to its node.
static void construct_run(TsWork *work) {
  Construct *c = tsi_work_record(Construct, work);
  WorkletNode *s = c->s;
  AudioWorklet *w = c->w;
  TsString *name = c->name;
  void *options = c->processor_options;
  free(c);
  s->prev = NULL;
  s->next = w->nodes;
  if (w->nodes) w->nodes->prev = s;
  w->nodes = s;
  s->listed = true;
  if (!construct_fn) {
    failed(s, ts_str_new_lit("no processor has been registered"));
    ts_str_drop(name);
    if (options) tsi_unknown_ops->drop(options);
    return;
  }
  TsAudioValue *processor = tsi_audio_value(AUDIO_PROCESSOR, NULL);
  processor->u.node = s->node;
  void *port = tsi_channel_port(s->conversation, 1);
  TsClosureRef *f = construct_fn;
  ((void (*)(void *, void *, void *, void *, void *, int64_t))f->code)(f->env, processor, name, port,
                                                                      options, 4);
  ts_audio_drop(processor);
  ts_port_drop(port);
  ts_str_drop(name);
  if (options) tsi_unknown_ops->drop(options);
}

// `new AudioWorkletNode(context, name, options)`: the node, and its processor
// asked for on the worklet's thread. `outputs` holds each output's channel
// count, or is empty where the options gave none; `params` is four numbers a
// parameter; `options` and `keys` are what the processor's constructor is
// told, which crosses to its thread as numbers and shared strings, and
// `processor_options` is copied the way a message is.
TsAudioValue *ts_audio_worklet_node(TsAudioValue *context, TsString *name, double inputs,
                                    double outputs, TsArray *channels, TsArray *params,
                                    TsArray *options, TsArray *keys, void *processor_options) {
  AudioEngine *e = tsi_audio_engine_of(context);
  AudioWorklet *w = atomic_load_explicit(&e->worklet, memory_order_acquire);
  if (!w) tsi_audio_throw("InvalidStateError", "AudioWorkletNode cannot be created: no module has been added");
  // First, since it is the one step here that can throw on a value the
  // program wrote, and nothing is made yet for a throw to leave behind.
  void *copied = processor_options
                     ? ts_clone_value(processor_options, ts_clone_unknown, tsi_unknown_ops)
                     : NULL;
  tsi_view_validate(channels);
  tsi_view_validate(params);
  tsi_view_validate(options);
  tsi_audio_worklet_ops = &ops_worklet;
  WorkletNode *s = calloc(1, sizeof *s);
  const int32_t nout = (int32_t)outputs;
  if (s) s->out_channels = calloc((size_t)(nout ? nout : 1), sizeof *s->out_channels);
  if (s && options->len) s->options = malloc((size_t)options->len * sizeof(double));
  if (s && keys->len) s->keys = malloc((size_t)keys->len * sizeof *s->keys);
  if (!s || !s->out_channels || (options->len && !s->options) || (keys->len && !s->keys)) {
    if (s) {
      free(s->keys);
      free(s->options);
      free(s->out_channels);
      free(s);
    }
    if (copied) tsi_unknown_ops->drop(copied);
    tsi_audio_throw("NotSupportedError", "out of memory making an AudioWorkletNode");
  }
  TsString **given = (TsString **)(void *)keys->data;
  for (int64_t k = 0; k < keys->len; k++) {
    ts_share_str(given[k]);
    ts_str_dup(given[k]);
    s->keys[k] = given[k];
  }
  s->nkeys = (int32_t)keys->len;
  const double *counts = (const double *)(const void *)channels->data;
  for (int32_t o = 0; o < nout; o++) s->out_channels[o] = channels->len ? (int32_t)counts[o] : 1;
  s->dynamic = channels->len == 0 && (int32_t)inputs == 1 && nout == 1;
  s->active = true;
  s->w = w;
  if (options->len) memcpy(s->options, options->data, (size_t)options->len * sizeof(double));
  s->noptions = (int32_t)options->len;
  s->conversation = tsi_channel_between(w->queue);
  tsi_channel_dup(s->conversation);
  pthread_mutex_lock(&w->lock);
  if (w->nconversations == w->conversations_cap) {
    int32_t cap = w->conversations_cap ? w->conversations_cap * 2 : 8;
    void **grown = realloc((void *)w->conversations, (size_t)cap * sizeof *grown);
    if (grown) {
      w->conversations = grown;
      w->conversations_cap = cap;
    }
  }
  if (w->nconversations < w->conversations_cap) w->conversations[w->nconversations++] = s->conversation;
  else tsi_channel_release(s->conversation);
  pthread_mutex_unlock(&w->lock);
  TsAudioValue *value = tsi_audio_node_custom(context, NODE_WORKLET, (int32_t)inputs, nout,
                                              (int32_t)(params->len / 4),
                                              (const double *)(const void *)params->data, s);
  s->node = value->u.node;
  Construct *c = calloc(1, sizeof *c);
  if (!c) {
    if (copied) tsi_unknown_ops->drop(copied);
    tsi_audio_throw("NotSupportedError", "out of memory making an AudioWorkletNode");
  }
  c->work.done = construct_run;
  c->w = w;
  c->s = s;
  c->processor_options = copied;
  ts_share_str(name);
  ts_str_dup(name);
  c->name = name;
  pthread_mutex_lock(&w->lock);
  tsi_pool_post(w->queue, &c->work);
  pthread_mutex_unlock(&w->lock);
  return value;
}

// `audioWorklet.port`, the main thread's end of the conversation with the
// global scope. The standard has the scope exist from the worklet's making,
// so asking for the port starts the thread `addModule` would have.
void *ts_audio_worklet_port(TsAudioValue *context) {
  AudioWorklet *w = worklet_start(tsi_audio_engine_of(context));
  return tsi_channel_port(w->scope, 0);
}

// The global scope's `port`, on the worklet's thread.
void *ts_audio_worklet_scope_port(void) {
  if (!self) tsi_throw_named("TypeError", "port outside an AudioWorkletGlobalScope");
  return tsi_channel_port(self->scope, 1);
}

// The node's end of its port, made on this thread.
void *ts_audio_worklet_node_port(TsAudioValue *node) {
  AudioNode *n = node ? node->u.node : NULL;
  if (!n || n->type != NODE_WORKLET) tsi_throw_named("TypeError", "not an AudioWorkletNode");
  WorkletNode *s = n->state;
  return tsi_channel_port(s->conversation, 0);
}

// What a processor that failed said, for `processorerror`.
TsString *ts_audio_worklet_node_error(TsAudioValue *node) {
  AudioNode *n = node ? node->u.node : NULL;
  if (!n || n->type != NODE_WORKLET) return ts_str_new_lit("");
  WorkletNode *s = n->state;
  if (!s->error) return ts_str_new_lit("");
  ts_str_dup(s->error);
  return s->error;
}

// ---- the worklet's own helpers, on its thread -------------------------------------------

void ts_audio_worklet_on_construct(void *closure) {
  if (construct_fn) ts_closure_drop(construct_fn);
  ts_obj_dup(closure);
  construct_fn = closure;
}

void ts_audio_worklet_bind(TsAudioValue *processor, void *step) {
  WorkletNode *s = worklet_node(processor);
  if (s->step) ts_closure_drop(s->step);
  ts_obj_dup(step);
  s->step = step;
}

void ts_audio_worklet_failed(TsAudioValue *processor, TsString *message) {
  WorkletNode *s = worklet_node(processor);
  ts_str_dup(message);
  failed(s, message);
  finish(s);
}

// The options a processor is constructed with, as the numbers the node's
// TypeScript wrote them as.
double ts_audio_worklet_options(TsAudioValue *processor, TsArray *out) {
  WorkletNode *s = worklet_node(processor);
  tsi_view_validate(out);
  int64_t n = out->len < s->noptions ? out->len : s->noptions;
  if (n > 0) memcpy(out->data, s->options, (size_t)n * sizeof(double));
  return s->noptions;
}

TsString *ts_audio_worklet_option_key(TsAudioValue *processor, double index) {
  WorkletNode *s = worklet_node(processor);
  if (!(index >= 0 && index < s->nkeys)) return ts_str_new_lit("");
  TsString *key = s->keys[(int32_t)index];
  ts_str_dup(key);
  return key;
}

// The shape of this quantum: the number of inputs and each one's channel
// count, zero where nothing is connected; the outputs' the same way; and each
// parameter's length, one where it holds one value for the quantum.
void ts_audio_worklet_shape(TsAudioValue *processor, TsArray *out) {
  WorkletNode *s = worklet_node(processor);
  AudioNode *node = s->node;
  AudioEngine *e = node->engine;
  tsi_view_validate(out);
  double *o = (double *)(void *)out->data;
  int64_t need = 3 + node->inputs + node->outputs + node->nparams;
  if (out->len < need) tsi_throw_named("RangeError", "the shape does not fit");
  int64_t k = 0;
  o[k++] = node->inputs;
  for (int32_t i = 0; i < node->inputs; i++) o[k++] = node->in_heads[i] ? node->in_bus[i].channels : 0;
  o[k++] = node->outputs;
  for (int32_t i = 0; i < node->outputs; i++) o[k++] = node->out_bus[i].channels;
  o[k++] = node->nparams;
  for (int32_t p = 0; p < node->nparams; p++) {
    const AudioParam *param = node->params[p];
    int32_t len = 1;
    if (!param->constant) {
      for (int32_t f = 1; f < e->quantum; f++) {
        if (param->values[f] != param->values[0]) {
          len = e->quantum;
          break;
        }
      }
    }
    o[k++] = len;
  }
}

void ts_audio_worklet_input(TsAudioValue *processor, double input, double channel, TsArray *dst) {
  WorkletNode *s = worklet_node(processor);
  AudioNode *node = s->node;
  tsi_view_validate(dst);
  const AudioBus *bus = &node->in_bus[(int32_t)input];
  int32_t c = (int32_t)channel;
  size_t bytes = (size_t)dst->len * sizeof(float);
  if (bus->silent || c >= bus->channels) memset(dst->data, 0, bytes);
  else memcpy(dst->data, bus->ch[c], bytes);
}

void ts_audio_worklet_param(TsAudioValue *processor, double index, TsArray *dst) {
  WorkletNode *s = worklet_node(processor);
  const AudioParam *param = s->node->params[(int32_t)index];
  tsi_view_validate(dst);
  float *d = (float *)(void *)dst->data;
  if (param->constant) {
    for (int64_t f = 0; f < dst->len; f++) d[f] = param->last;
  } else {
    memcpy(d, param->values, (size_t)dst->len * sizeof(float));
  }
}

void ts_audio_worklet_output(TsAudioValue *processor, double output, double channel, TsArray *src) {
  WorkletNode *s = worklet_node(processor);
  AudioBus *bus = &s->node->out_bus[(int32_t)output];
  int32_t c = (int32_t)channel;
  tsi_view_validate(src);
  if (bus->silent || c >= bus->channels) return;
  memcpy(bus->ch[c], src->data, (size_t)src->len * sizeof(float));
}

// The global scope's `sampleRate`, `renderQuantumSize`, `currentFrame` and
// `currentTime`, which are the context's.
double ts_audio_worklet_rate(void) { return self ? (double)self->e->rate : 0; }
double ts_audio_worklet_quantum(void) { return self ? self->e->quantum : 128; }
double ts_audio_worklet_frame(void) {
  return self ? (double)atomic_load_explicit(&self->e->frame, memory_order_relaxed) : 0;
}

// `registerProcessor`, told to the main thread: the name and its parameters,
// `names` beside four numbers each in `numbers`.
void ts_audio_worklet_register(TsString *name, TsArray *names, TsArray *numbers) {
  AudioWorklet *w = self;
  if (!w) tsi_throw_named("TypeError", "registerProcessor outside an AudioWorkletGlobalScope");
  tsi_view_validate(numbers);
  WorkletProcessor *p = calloc(1, sizeof *p);
  if (!p) tsi_throw_named("RangeError", "out of memory registering a processor");
  p->name = strdup(tsi_cstr(name));
  p->nparams = (int32_t)names->len;
  p->param_names = calloc((size_t)(p->nparams ? p->nparams : 1), sizeof *p->param_names);
  p->params = malloc((size_t)(p->nparams ? p->nparams : 1) * 4 * sizeof(double));
  if (!p->name || !p->param_names || !p->params) {
    processor_free(p);
    tsi_throw_named("RangeError", "out of memory registering a processor");
  }
  TsString **strings = (TsString **)(void *)names->data;
  for (int32_t i = 0; i < p->nparams; i++) p->param_names[i] = strdup(tsi_cstr(strings[i]));
  if (p->nparams) memcpy(p->params, numbers->data, (size_t)p->nparams * 4 * sizeof(double));
  AudioRegisteredNotice *told = calloc(1, sizeof *told);
  if (!told) {
    processor_free(p);
    tsi_throw_named("RangeError", "out of memory registering a processor");
  }
  pthread_mutex_lock(&w->lock);
  WorkletProcessor **tail = &w->processors;
  while (*tail) tail = &(*tail)->next;
  *tail = p;
  told->count = ++w->nprocessors;
  pthread_mutex_unlock(&w->lock);
  told->notice.kind = NOTICE_REGISTERED;
  tsi_audio_notice(w->e, &told->notice);
}

static WorkletProcessor *processor_at(TsAudioValue *context, double index) {
  AudioEngine *e = tsi_audio_engine_of(context);
  AudioWorklet *w = atomic_load_explicit(&e->worklet, memory_order_acquire);
  if (!w) return NULL;
  pthread_mutex_lock(&w->lock);
  WorkletProcessor *p = w->processors;
  for (int32_t i = 0; p && i < (int32_t)index; i++) p = p->next;
  pthread_mutex_unlock(&w->lock);
  return p;
}

// The main thread's reading of what has been registered, up to the count a
// registration's notice carried, which is when Chrome's main thread is told.
TsString *ts_audio_worklet_processor_name(TsAudioValue *context, double index) {
  WorkletProcessor *p = processor_at(context, index);
  return ts_str_new_lit(p ? p->name : "");
}

double ts_audio_worklet_processor_params(TsAudioValue *context, double index, TsArray *out) {
  WorkletProcessor *p = processor_at(context, index);
  if (!p) return 0;
  tsi_view_validate(out);
  int64_t n = (int64_t)p->nparams * 4;
  if (out->len < n) n = out->len;
  if (n) memcpy(out->data, p->params, (size_t)n * sizeof(double));
  return p->nparams;
}

TsString *ts_audio_worklet_processor_param_name(TsAudioValue *context, double index, double param) {
  WorkletProcessor *p = processor_at(context, index);
  if (!p || !(param >= 0 && param < p->nparams)) return ts_str_new_lit("");
  return ts_str_new_lit(p->param_names[(int32_t)param]);
}
