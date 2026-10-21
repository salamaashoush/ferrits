// The Web Audio engine: contexts, the graph, and the render loop.
//
// The standard's own model is two threads, and so is this. The control thread
// is the loop's: every call a program makes is validated here, synchronously,
// and becomes a message. The render thread takes the messages at the top of a
// render quantum, which is the standard's "atomically swap the control message
// queue", and then renders the graph a quantum at a time: SDL's device callback
// for an `AudioContext`, a thread of its own for an `OfflineAudioContext`.
//
// Going back, the render thread pushes notices onto a lock-free stack and
// rings the loop once per batch; the loop frees what the notices hand back
// and tells TypeScript what happened. `docs/design/audio.md` has the reasons
// for each of these and the numbers behind the buffer pool.

#include "audio.h"

#include "async.h"
#include "except.h"
#include "text.h"

#include <math.h>
#include <stdlib.h>
#include <string.h>


// ---- memory -----------------------------------------------------------------------

enum { LINE = 64 };

static size_t round_line(size_t bytes) { return (bytes + LINE - 1) & ~(size_t)(LINE - 1); }

static void *line_alloc(size_t bytes) {
  void *p = aligned_alloc(LINE, round_line(bytes ? bytes : 1));
  if (!p) tsi_audio_throw("NotSupportedError", "not enough memory for the audio graph");
  return p;
}

static void *zalloc(size_t bytes) {
  void *p = calloc(1, bytes ? bytes : 1);
  if (!p) tsi_audio_throw("NotSupportedError", "not enough memory for the audio graph");
  return p;
}

AudioGarbage *tsi_audio_garbage(void (*release)(void *), void *ptr) {
  AudioGarbage *g = zalloc(sizeof *g);
  g->notice.kind = NOTICE_GARBAGE;
  g->free = release;
  g->ptr = ptr;
  return g;
}

// ---- the control message queue --------------------------------------------------

static void queue_init(AudioQueue *q) {
  AudioMsg *stub = zalloc(sizeof *stub);
  q->head = stub;
  q->first = stub;
  q->seen = stub;
  atomic_init(&q->tail, stub);
}

AudioMsg *tsi_audio_msg(AudioEngine *e, int32_t op) {
  AudioQueue *q = &e->queue;
  AudioMsg *m = NULL;
  if (q->first == q->seen) q->seen = atomic_load_explicit(&q->tail, memory_order_acquire);
  if (q->first != q->seen) {
    m = q->first;
    q->first = atomic_load_explicit(&m->next, memory_order_relaxed);
  } else {
    m = malloc(sizeof *m);
    if (!m) tsi_audio_throw("NotSupportedError", "not enough memory for the audio graph");
  }
  memset(m, 0, sizeof *m);
  m->op = op;
  return m;
}

void tsi_audio_send(AudioEngine *e, AudioMsg *m) {
  atomic_store_explicit(&m->next, NULL, memory_order_relaxed);
  atomic_store_explicit(&e->queue.head->next, m, memory_order_release);
  e->queue.head = m;
}

static AudioMsg *queue_pop(AudioQueue *q) {
  AudioMsg *tail = atomic_load_explicit(&q->tail, memory_order_relaxed);
  AudioMsg *next = atomic_load_explicit(&tail->next, memory_order_acquire);
  if (!next) return NULL;
  atomic_store_explicit(&q->tail, next, memory_order_release);
  return next;
}

static void queue_free(AudioQueue *q) {
  AudioMsg *m = q->first;
  while (m) {
    AudioMsg *next = atomic_load_explicit(&m->next, memory_order_relaxed);
    free(m);
    m = next;
  }
}

// ---- notices ------------------------------------------------------------------------

static void bell_done(TsWork *w);

void tsi_audio_notice(AudioEngine *e, AudioNotice *n) {
  AudioNotice *old = atomic_load_explicit(&e->notices, memory_order_relaxed);
  do {
    n->next = old;
  } while (!atomic_compare_exchange_weak_explicit(&e->notices, &old, n, memory_order_release,
                                                  memory_order_relaxed));
  if (old) return;
  if (atomic_exchange_explicit(&e->rung, true, memory_order_acq_rel)) return;
  tsi_pool_post(e->home, &e->bell);
}

// ---- the buffer pool ------------------------------------------------------------------
//
// Every bus borrows its channels from here for as long as a reader needs them,
// and gives them back as soon as the last one has read: a node's output goes
// back the moment its consumer has mixed it, so the next node writes into
// storage that is still in cache. A buffer carries its count in the line
// before its samples, which is what lets a node pass its input through as its
// output without a copy.

static int32_t *buffer_refs(float *data) { return (int32_t *)(void *)((char *)data - LINE); }

static float *buffer_new(AudioEngine *e) {
  char *block = aligned_alloc(LINE, LINE + round_line((size_t)e->quantum * sizeof(float)));
  if (!block) return NULL;
  *(int32_t *)(void *)block = 0;
  return (float *)(void *)(block + LINE);
}

static void buffer_free(float *data) { free((char *)data - LINE); }

static void pool_push(AudioEngine *e, float *data) {
  if (e->npool == e->pool_cap) {
    int32_t cap = e->pool_cap ? e->pool_cap * 2 : 64;
    float **pool = realloc(e->pool, (size_t)cap * sizeof *pool);
    if (!pool) {
      // Nowhere to keep it: the buffer is lost to the pool rather than the
      // quantum, and it is counted out so teardown does not look for it.
      buffer_free(data);
      e->pool_total--;
      return;
    }
    e->pool = pool;
    e->pool_cap = cap;
  }
  e->pool[e->npool++] = data;
}

float *tsi_audio_buffer(AudioEngine *e) {
  float *data;
  if (e->npool > 0) {
    data = e->pool[--e->npool];
  } else {
    data = buffer_new(e);
    if (!data) return NULL;
    e->pool_total++;
  }
  *buffer_refs(data) = 1;
  return data;
}

void tsi_audio_retain_buffer(float *data) { (*buffer_refs(data))++; }

void tsi_audio_release_buffer(AudioEngine *e, float *data) {
  if (!data || data == e->zeros) return;
  if (--*buffer_refs(data) > 0) return;
  pool_push(e, data);
}

bool tsi_audio_bus_alloc(AudioEngine *e, AudioBus *bus, int32_t channels) {
  bus->channels = channels;
  bus->silent = false;
  for (int32_t c = 0; c < channels; c++) {
    float *data = tsi_audio_buffer(e);
    if (!data) {
      for (int32_t k = 0; k < c; k++) tsi_audio_release_buffer(e, bus->ch[k]);
      for (int32_t k = 0; k < channels; k++) bus->ch[k] = e->zeros;
      bus->silent = true;
      return false;
    }
    bus->ch[c] = data;
  }
  return true;
}

// The channel count stays: it is what a reader's mixing is computed from even
// once the samples are gone, and a reader that comes late reads silence.
void tsi_audio_bus_release(AudioEngine *e, AudioBus *bus) {
  for (int32_t c = 0; c < bus->channels; c++) {
    if (bus->ch[c]) tsi_audio_release_buffer(e, bus->ch[c]);
    bus->ch[c] = e->zeros;
  }
  bus->silent = true;
}

static void bus_silence(AudioEngine *e, AudioBus *bus, int32_t channels) {
  bus->channels = channels;
  bus->silent = true;
  for (int32_t c = 0; c < channels; c++) bus->ch[c] = e->zeros;
}

void tsi_audio_bus_zero_from(AudioBus *bus, int32_t frame, int32_t frames) {
  for (int32_t c = 0; c < bus->channels; c++)
    memset(bus->ch[c] + frame, 0, (size_t)frames * sizeof(float));
}

// ---- mixing -----------------------------------------------------------------------------
//
// Summing one bus into another, up- or down-mixed on the way. The speaker
// layouts are the standard's: mono, stereo, quad and 5.1, with the matrices
// its "Channel Up-Mixing and Down-Mixing" gives; any other pair of counts, or
// a discrete interpretation, maps channel to channel and drops or zero-fills.

static void add(float *restrict into, const float *restrict from, int32_t n) {
  for (int32_t i = 0; i < n; i++) into[i] += from[i];
}

static void add_scaled(float *restrict into, const float *restrict from, float k, int32_t n) {
  for (int32_t i = 0; i < n; i++) into[i] += k * from[i];
}

static bool speaker_layout(int32_t channels) {
  return channels == 1 || channels == 2 || channels == 4 || channels == 6;
}

void tsi_audio_mix(AudioEngine *e, AudioBus *into, const AudioBus *from, int32_t interpretation) {
  if (from->silent) return;
  const int32_t n = e->quantum;
  const int32_t out = into->channels;
  const int32_t in = from->channels;
  float *const *o = into->ch;
  float *const *x = from->ch;
  if (out == in) {
    for (int32_t c = 0; c < out; c++) add(o[c], x[c], n);
    return;
  }
  if (interpretation == INTERPRET_DISCRETE || !speaker_layout(out) || !speaker_layout(in)) {
    int32_t m = out < in ? out : in;
    for (int32_t c = 0; c < m; c++) add(o[c], x[c], n);
    return;
  }
  const float r = 0.70710678118654752f;
  if (in < out) {
    if (in == 1) {
      if (out == 2 || out == 4) {
        add(o[0], x[0], n);
        add(o[1], x[0], n);
      } else {
        add(o[2], x[0], n);
      }
    } else if (in == 2) {
      add(o[0], x[0], n);
      add(o[1], x[1], n);
    } else {
      add(o[0], x[0], n);
      add(o[1], x[1], n);
      add(o[4], x[2], n);
      add(o[5], x[3], n);
    }
    return;
  }
  if (out == 1) {
    if (in == 2) {
      add_scaled(o[0], x[0], 0.5f, n);
      add_scaled(o[0], x[1], 0.5f, n);
    } else if (in == 4) {
      for (int32_t c = 0; c < 4; c++) add_scaled(o[0], x[c], 0.25f, n);
    } else {
      add_scaled(o[0], x[0], r, n);
      add_scaled(o[0], x[1], r, n);
      add(o[0], x[2], n);
      add_scaled(o[0], x[4], 0.5f, n);
      add_scaled(o[0], x[5], 0.5f, n);
    }
  } else if (out == 2) {
    if (in == 4) {
      add_scaled(o[0], x[0], 0.5f, n);
      add_scaled(o[0], x[2], 0.5f, n);
      add_scaled(o[1], x[1], 0.5f, n);
      add_scaled(o[1], x[3], 0.5f, n);
    } else {
      add(o[0], x[0], n);
      add_scaled(o[0], x[2], r, n);
      add_scaled(o[0], x[4], r, n);
      add(o[1], x[1], n);
      add_scaled(o[1], x[2], r, n);
      add_scaled(o[1], x[5], r, n);
    }
  } else {
    add(o[0], x[0], n);
    add_scaled(o[0], x[2], r, n);
    add(o[1], x[1], n);
    add_scaled(o[1], x[2], r, n);
    add(o[2], x[4], n);
    add(o[3], x[5], n);
  }
}

// ---- time ---------------------------------------------------------------------------------

double tsi_audio_now(AudioEngine *e) {
  return (double)atomic_load_explicit(&e->frame, memory_order_relaxed) / (double)e->rate;
}

// Chrome's `TimeToSampleFrame`: the frame at 1024 times the rate, rounded,
// then brought back, so that `k / rate * rate` lands on `k`.
size_t tsi_audio_time_frame(double time, double rate, int32_t rounding) {
  double frame = round(time * rate * 1024) / 1024;
  frame = rounding < 0 ? floor(frame) : rounding > 0 ? ceil(frame) : round(frame);
  if (frame >= 18446744073709551615.0) return SIZE_MAX;
  return (size_t)frame;
}

// ---- scheduled sources ---------------------------------------------------------------------

void tsi_audio_finish(AudioNode *node, AudioEngine *e) {
  if (node->sched.state == SOURCE_FINISHED) return;
  node->sched.state = SOURCE_FINISHED;
  node->ended.kind = NOTICE_ENDED;
  tsi_audio_notice(e, &node->ended);
  e->dirty = true;
}

// Chrome's `UpdateSchedulingInfo`: which frames of this quantum the source
// plays, zeroing the rest of `out`, and where between frames it truly starts.
AudioSpan tsi_audio_schedule(AudioNode *node, AudioEngine *e) {
  AudioSpan span = {0, 0, 0};
  AudioBus *out = &node->out_bus[0];
  const double rate = (double)e->rate;
  const size_t quantum = (size_t)e->quantum;
  const size_t start_q = (size_t)atomic_load_explicit(&e->frame, memory_order_relaxed);
  const size_t end_q = start_q + quantum;
  AudioSchedule *s = &node->sched;
  const size_t start = tsi_audio_time_frame(s->start, rate, 1);
  const bool known_end = s->stop >= 0;
  const size_t end = known_end ? tsi_audio_time_frame(s->stop, rate, 1) : 0;
  if (known_end && end <= start_q) tsi_audio_finish(node, e);
  if (s->state == SOURCE_UNSCHEDULED || s->state == SOURCE_FINISHED || start >= end_q) {
    bus_silence(e, out, out->channels ? out->channels : 1);
    return span;
  }
  if (s->state == SOURCE_SCHEDULED) {
    s->state = SOURCE_PLAYING;
    span.start_offset = s->start * rate - (double)start;
  }
  size_t offset = start > start_q ? start - start_q : 0;
  if (offset > quantum) offset = quantum;
  size_t frames = quantum - offset;
  if (!frames) {
    bus_silence(e, out, out->channels ? out->channels : 1);
    return span;
  }
  span.offset = (int32_t)offset;
  span.frames = (int32_t)frames;
  if (known_end && end >= start_q && end <= end_q) {
    if (end < end_q) {
      size_t zero_from = end - start_q;
      size_t zero = quantum - zero_from;
      span.frames = zero > frames ? 0 : (int32_t)(frames - zero);
    }
    tsi_audio_finish(node, e);
  }
  return span;
}

// ---- the graph, on the render thread -----------------------------------------------------

const AudioBus *tsi_audio_source(const AudioEdge *edge) {
  return edge->stale ? &edge->from->prev_bus[edge->output] : &edge->from->out_bus[edge->output];
}

void tsi_audio_consumed(AudioEngine *e, AudioEdge *edge) {
  if (edge->stale) return;
  AudioNode *from = edge->from;
  int32_t *readers = &from->readers[edge->output];
  if (*readers > 0 && --*readers == 0) tsi_audio_bus_release(e, &from->out_bus[edge->output]);
}

static int32_t input_channels(AudioNode *node, int32_t input) {
  int32_t max = 1;
  for (AudioEdge *edge = node->in_heads[input]; edge; edge = edge->next_in) {
    int32_t c = tsi_audio_source(edge)->channels;
    if (c > max) max = c;
  }
  switch (node->r_channel_mode) {
    case CHANNEL_CLAMPED_MAX: return max < node->r_channel_count ? max : node->r_channel_count;
    case CHANNEL_EXPLICIT: return node->r_channel_count;
    default: return max;
  }
}

// One input for this quantum: nothing, a view of the one connection's own
// storage when no mixing is needed, or a sum.
static void gather(AudioEngine *e, AudioNode *node, int32_t input) {
  AudioBus *in = &node->in_bus[input];
  const int32_t channels = input_channels(node, input);
  AudioEdge *head = node->in_heads[input];
  bool any = false;
  for (AudioEdge *edge = head; edge; edge = edge->next_in)
    if (!tsi_audio_source(edge)->silent) any = true;
  if (!any) {
    bus_silence(e, in, channels);
  } else if (head && !head->next_in && tsi_audio_source(head)->channels == channels) {
    *in = *tsi_audio_source(head);
    for (int32_t c = 0; c < channels; c++) tsi_audio_retain_buffer(in->ch[c]);
  } else if (tsi_audio_bus_alloc(e, in, channels)) {
    for (int32_t c = 0; c < channels; c++) memset(in->ch[c], 0, (size_t)e->quantum * sizeof(float));
    for (AudioEdge *edge = head; edge; edge = edge->next_in)
      tsi_audio_mix(e, in, tsi_audio_source(edge), node->r_interpretation);
  }
  for (AudioEdge *edge = head; edge; edge = edge->next_in) tsi_audio_consumed(e, edge);
}

static void visit(AudioEngine *e, AudioNode *node);

static void visit_edge(AudioEngine *e, AudioEdge *edge) {
  if (edge->from->visiting) {
    edge->stale = true;
    edge->from->keeps_prev = true;
    return;
  }
  visit(e, edge->from);
}

// Chrome's pull, as an order: a node's inputs in the order they were
// connected, then its parameters', then the node. An edge back into a node
// still being walked is a cycle, and it reads what that node made last
// quantum, so a cycle delays by one quantum wherever it is closed; Chrome
// neither splits a cycle at its delay nor mutes one that has none.
static void visit(AudioEngine *e, AudioNode *node) {
  if (node->visited || node->visiting) return;
  node->visiting = true;
  node->pulled = e->pulling;
  for (int32_t i = 0; i < node->inputs; i++)
    for (AudioEdge *edge = node->in_heads[i]; edge; edge = edge->next_in) visit_edge(e, edge);
  for (int32_t p = 0; p < node->nparams; p++)
    for (AudioEdge *edge = node->params[p]->inputs; edge; edge = edge->next_in) visit_edge(e, edge);
  node->visiting = false;
  node->visited = true;
  e->order[e->norder++] = node;
}

static void order_graph(AudioEngine *e) {
  e->norder = 0;
  for (int32_t i = 0; i < e->nnodes; i++) {
    AudioNode *node = e->nodes[i];
    node->visited = false;
    node->visiting = false;
    node->keeps_prev = false;
    for (AudioEdge *edge = node->out_head; edge; edge = edge->next_out) edge->stale = false;
  }
  // The listener first, whose parameters every panner reads; then what the
  // destination pulls; then whatever nothing pulls, which still keeps its
  // schedule so a source nobody hears ends when it should.
  if (e->listener) visit(e, e->listener);
  e->pulling = true;
  visit(e, e->destination);
  e->pulling = false;
  for (int32_t i = 0; i < e->nnodes; i++) visit(e, e->nodes[i]);
  for (int32_t i = 0; i < e->norder; i++) {
    AudioNode *node = e->order[i];
    node->order = i;
    if (!node->keeps_prev)
      for (int32_t o = 0; o < node->outputs; o++) tsi_audio_bus_release(e, &node->prev_bus[o]);
  }
  e->dirty = false;
}

// ---- lifetime -----------------------------------------------------------------------------------

static bool has_inputs(const AudioNode *node) {
  for (int32_t i = 0; i < node->inputs; i++)
    if (node->in_heads[i]) return true;
  for (int32_t p = 0; p < node->nparams; p++)
    if (node->params[p]->inputs) return true;
  return false;
}

static bool is_source(const AudioNode *node) {
  return node->type == NODE_OSCILLATOR || node->type == NODE_CONSTANT ||
         node->type == NODE_BUFFER_SOURCE;
}

// A node goes once nothing can reach it and nothing it does is still audible:
// the program has let go of it, nothing is connected into it, and it is not a
// source still playing or a processor still sounding its tail.
static bool removable(const AudioNode *node) {
  if (!node->dropped || node->gone) return false;
  if (node->type == NODE_DESTINATION || node->type == NODE_LISTENER) return false;
  if (has_inputs(node)) return false;
  if (is_source(node))
    return node->sched.state == SOURCE_UNSCHEDULED || node->sched.state == SOURCE_FINISHED;
  return node->quiet || !tsi_audio_ops(node->type)->tail;
}

static void unlink_in(AudioEdge *edge) {
  AudioEdge **at = edge->param ? &edge->param->inputs : &edge->to->in_heads[edge->input];
  while (*at && *at != edge) at = &(*at)->next_in;
  if (*at) *at = edge->next_in;
  edge->next_in = NULL;
}

static void unlink_out(AudioEdge *edge) {
  AudioEdge **at = &edge->from->out_head;
  while (*at && *at != edge) at = &(*at)->next_out;
  if (*at) *at = edge->next_out;
  edge->next_out = NULL;
}

static void remove_node(AudioEngine *e, AudioNode *node) {
  for (int32_t o = 0; o < node->outputs; o++) tsi_audio_bus_release(e, &node->prev_bus[o]);
  for (AudioEdge *edge = node->out_head; edge;) {
    AudioEdge *next = edge->next_out;
    unlink_in(edge);
    edge->next_out = NULL;
    edge->garbage.notice.kind = NOTICE_GARBAGE;
    edge->garbage.free = free;
    edge->garbage.ptr = edge;
    edge->garbage.embedded = true;
    tsi_audio_notice(e, &edge->garbage.notice);
    edge = next;
  }
  node->out_head = NULL;
  for (int32_t i = 0; i < e->nnodes; i++) {
    if (e->nodes[i] != node) continue;
    e->nodes[i] = e->nodes[--e->nnodes];
    break;
  }
  const AudioNodeOps *ops = tsi_audio_ops(node->type);
  if (ops && ops->gone) ops->gone(node, e);
  node->gone = true;
  node->gone_notice.kind = NOTICE_NODE_GONE;
  tsi_audio_notice(e, &node->gone_notice);
  e->dirty = true;
}

static void collect(AudioEngine *e) {
  bool again = true;
  while (again) {
    again = false;
    for (int32_t i = 0; i < e->nnodes; i++) {
      AudioNode *node = e->nodes[i];
      if (!removable(node)) continue;
      remove_node(e, node);
      again = true;
      break;
    }
  }
}

// ---- messages, on the render thread ----------------------------------------------------------

static void handle(AudioEngine *e, AudioMsg *m) {
  switch (m->op) {
    case MSG_ADD_NODE: {
      AudioNode *node = m->p0;
      if (m->p1) {
        AudioNode **nodes = m->p1;
        if (e->nnodes) memcpy(nodes, e->nodes, (size_t)e->nnodes * sizeof *nodes);
        AudioGarbage *g = m->p2;
        g->ptr = e->nodes;
        e->nodes = nodes;
        e->order = nodes + m->i0;
        e->node_cap = m->i0;
        tsi_audio_notice(e, &g->notice);
      }
      e->nodes[e->nnodes++] = node;
      if (node->type == NODE_LISTENER) e->listener = node;
      e->dirty = true;
      break;
    }
    case MSG_CONNECT: {
      AudioEdge *edge = m->p0;
      edge->next_out = edge->from->out_head;
      edge->from->out_head = edge;
      // Inputs are summed in the order they were connected, which is the
      // order a float sum of three or more is defined by.
      AudioEdge **at = edge->param ? &edge->param->inputs : &edge->to->in_heads[edge->input];
      while (*at) at = &(*at)->next_in;
      edge->next_in = NULL;
      *at = edge;
      e->dirty = true;
      break;
    }
    case MSG_DISCONNECT: {
      AudioEdge *edge = m->p0;
      unlink_in(edge);
      unlink_out(edge);
      edge->garbage.notice.kind = NOTICE_GARBAGE;
      edge->garbage.free = free;
      edge->garbage.ptr = edge;
      edge->garbage.embedded = true;
      tsi_audio_notice(e, &edge->garbage.notice);
      e->dirty = true;
      break;
    }
    case MSG_DROPPED: {
      AudioNode *node = m->p0;
      node->dropped = true;
      e->dirty = true;
      break;
    }
    case MSG_START: {
      AudioNode *node = m->p0;
      AudioSchedule *s = &node->sched;
      double now = tsi_audio_now(e);
      s->start = m->d0 > now ? m->d0 : now;
      s->state = SOURCE_SCHEDULED;
      if (m->i0) {
        s->grain = true;
        s->offset = m->d1;
        s->duration = m->d2;
        s->duration_given = m->i1 != 0;
      }
      const AudioNodeOps *ops = tsi_audio_ops(node->type);
      if (ops->set) ops->set(node, e, m);
      break;
    }
    case MSG_STOP: {
      AudioNode *node = m->p0;
      node->sched.stop = m->d0 > 0 ? m->d0 : 0;
      break;
    }
    case MSG_CHANNELS: {
      AudioNode *node = m->p0;
      node->r_channel_count = m->i0;
      node->r_channel_mode = m->i1;
      node->r_interpretation = m->i2;
      const AudioNodeOps *ops = tsi_audio_ops(node->type);
      if (ops->set) ops->set(node, e, m);
      break;
    }
    case MSG_SET: {
      AudioNode *node = m->p0;
      const AudioNodeOps *ops = tsi_audio_ops(node->type);
      if (ops->set) ops->set(node, e, m);
      break;
    }
    case MSG_BUFFERS: {
      float **buffers = m->p0;
      for (int32_t i = 0; i < m->i0; i++) pool_push(e, buffers[i]);
      e->pool_total += m->i0;
      tsi_audio_notice(e, &((AudioGarbage *)m->p1)->notice);
      break;
    }
    case MSG_SET + 100: {
      // An offline suspension, kept in frame order.
      AudioRequest *r = m->p1;
      AudioRequest **slot = &e->suspends;
      while (*slot && (*slot)->frame <= r->frame) slot = (AudioRequest **)(void *)&(*slot)->notice.next;
      r->notice.next = (AudioNotice *)*slot;
      *slot = r;
      break;
    }
    case MSG_REQUEST: {
      AudioRequest *r = m->p0;
      switch (r->op) {
        case STATE_RUNNING:
          e->r_running = true;
          atomic_store_explicit(&e->state, STATE_RUNNING, memory_order_release);
          break;
        case STATE_SUSPENDED:
          e->r_running = false;
          atomic_store_explicit(&e->state, STATE_SUSPENDED, memory_order_release);
          break;
        case STATE_CLOSED:
          e->r_running = false;
          atomic_store_explicit(&e->state, STATE_CLOSED, memory_order_release);
          break;
        default: break;
      }
      r->ok = true;
      r->frame = atomic_load_explicit(&e->frame, memory_order_relaxed);
      tsi_audio_notice(e, &r->notice);
      break;
    }
    default: break;
  }
}

static void drain_messages(AudioEngine *e) {
  for (AudioMsg *m = queue_pop(&e->queue); m; m = queue_pop(&e->queue)) handle(e, m);
}

// ---- one render quantum ----------------------------------------------------------------------------

static void render_node(AudioEngine *e, AudioNode *node) {
  const AudioNodeOps *ops = tsi_audio_ops(node->type);
  for (int32_t p = 0; p < node->nparams; p++) tsi_audio_param_render(node->params[p], e);
  bool loud = false;
  for (int32_t i = 0; i < node->inputs; i++) {
    gather(e, node, i);
    if (!node->in_bus[i].silent) loud = true;
  }
  const int64_t frame = atomic_load_explicit(&e->frame, memory_order_relaxed);
  // Chrome's `PropagatesSilence`, to the comparison: the tail is asked now,
  // not when the input last sounded, so a curve set since counts.
  if (!loud && node->inputs > 0 && ops->tail &&
      node->loud_until + ops->tail(node, e) < (double)frame / (double)e->rate) {
    // Silence in, and nothing left ringing: the output is silence too,
    // without asking the processor, which is most of what an idle graph
    // costs.
    for (int32_t o = 0; o < node->outputs; o++) {
      int32_t channels = node->out_bus[o].channels ? node->out_bus[o].channels : node->in_bus[0].channels;
      bus_silence(e, &node->out_bus[o], channels);
    }
    if (!node->quiet) {
      node->quiet = true;
      if (node->dropped) e->dirty = true;
    }
  } else {
    ops->process(node, e);
    node->quiet = false;
  }
  if (loud) node->loud_until = (double)(frame + e->quantum) / (double)e->rate;
  for (int32_t i = 0; i < node->inputs; i++) tsi_audio_bus_release(e, &node->in_bus[i]);
  // What a stale edge reads next quantum is this quantum's output, kept.
  if (node->keeps_prev) {
    for (int32_t o = 0; o < node->outputs; o++) {
      tsi_audio_bus_release(e, &node->prev_bus[o]);
      node->prev_bus[o] = node->out_bus[o];
      if (!node->out_bus[o].silent)
        for (int32_t c = 0; c < node->out_bus[o].channels; c++) tsi_audio_retain_buffer(node->prev_bus[o].ch[c]);
    }
  }
  for (int32_t o = 0; o < node->outputs; o++) node->readers[o] = 0;
  for (AudioEdge *edge = node->out_head; edge; edge = edge->next_out)
    if (!edge->stale) node->readers[edge->output]++;
  if (node->type == NODE_DESTINATION) return;
  for (int32_t o = 0; o < node->outputs; o++)
    if (node->readers[o] == 0) tsi_audio_bus_release(e, &node->out_bus[o]);
}

// Chrome renders every quantum with subnormals flushed to zero, read and
// written, which both the last bits of a decaying filter and its speed
// depend on: on x86 a feedback loop ringing down through subnormals takes a
// microcode assist on every operation.
#if defined(__x86_64__) || defined(__i386__)
#include <xmmintrin.h>
typedef uint32_t FpMode;
static FpMode flush_subnormals(void) {
  const FpMode mode = _mm_getcsr();
  _mm_setcsr(mode | 0x8040);
  return mode;
}
static void restore_subnormals(FpMode mode) { _mm_setcsr(mode); }
#elif defined(__aarch64__)
typedef uint64_t FpMode;
static FpMode flush_subnormals(void) {
  FpMode mode;
  __asm__ volatile("mrs %0, fpcr" : "=r"(mode));
  __asm__ volatile("msr fpcr, %0" : : "r"(mode | ((FpMode)1 << 24)));
  return mode;
}
static void restore_subnormals(FpMode mode) { __asm__ volatile("msr fpcr, %0" : : "r"(mode)); }
#else
typedef int FpMode;
static FpMode flush_subnormals(void) { return 0; }
static void restore_subnormals(FpMode mode) { (void)mode; }
#endif

static bool render_graph(AudioEngine *e, float *const *out, int32_t channels);

bool tsi_audio_render(AudioEngine *e, float *const *out, int32_t channels) {
  const FpMode mode = flush_subnormals();
  const bool ran = render_graph(e, out, channels);
  restore_subnormals(mode);
  return ran;
}

static bool render_graph(AudioEngine *e, float *const *out, int32_t channels) {
  drain_messages(e);
  const int32_t n = e->quantum;
  if (!e->r_running) {
    for (int32_t c = 0; c < channels; c++) memset(out[c], 0, (size_t)n * sizeof(float));
    return false;
  }
  if (e->dirty) {
    collect(e);
    order_graph(e);
  }
  for (int32_t i = 0; i < e->norder; i++) render_node(e, e->order[i]);
  // The destination's input, mixed to the context's channels: the two differ
  // where a program set the destination's `channelCount`, and the output is
  // then up- or down-mixed as the speaker layouts say, which is Chrome's.
  AudioNode *dest = e->destination;
  const AudioBus *bus = &dest->out_bus[0];
  if (!bus->silent && bus->channels == channels) {
    for (int32_t c = 0; c < channels; c++) memcpy(out[c], bus->ch[c], (size_t)n * sizeof(float));
  } else {
    AudioBus planes = {.channels = channels, .silent = false};
    for (int32_t c = 0; c < channels; c++) {
      memset(out[c], 0, (size_t)n * sizeof(float));
      planes.ch[c] = out[c];
    }
    tsi_audio_mix(e, &planes, bus, INTERPRET_SPEAKERS);
  }
  for (int32_t i = 0; i < e->norder; i++) {
    AudioNode *node = e->order[i];
    for (int32_t o = 0; o < node->outputs; o++) {
      tsi_audio_bus_release(e, &node->out_bus[o]);
      node->readers[o] = 0;
    }
  }
  atomic_store_explicit(&e->frame, atomic_load_explicit(&e->frame, memory_order_relaxed) + n,
                        memory_order_release);
  return true;
}

// ---- the context, on the control thread ---------------------------------------------------------

typedef struct AudioOut {
  struct AudioOut *next;
  double values[5];
} AudioOut;

// What the loop has for TypeScript: one list across every context, drained
// by one dispatcher that closes over nothing.
static AudioOut *out_head;
static AudioOut *out_tail;
static void *dispatcher;
static bool dispatch_queued;
static uint64_t next_engine_id = 1;

static void emit(double kind, double context, double a, double b, double c) {
  AudioOut *o = malloc(sizeof *o);
  if (!o) return;
  o->next = NULL;
  o->values[0] = kind;
  o->values[1] = context;
  o->values[2] = a;
  o->values[3] = b;
  o->values[4] = c;
  if (out_tail) out_tail->next = o;
  else out_head = o;
  out_tail = o;
  if (dispatcher && !dispatch_queued) {
    dispatch_queued = true;
    ts_queue_microtask(dispatcher);
  }
}

void ts_audio_dispatcher(void *closure) {
  if (dispatcher) return;
  ts_obj_dup(closure);
  dispatcher = closure;
}

// The next thing that happened, into `out`: its kind, the context's id and
// three numbers the kind gives meaning to. False once there is nothing.
int32_t ts_audio_next(TsArray *out) {
  dispatch_queued = false;
  AudioOut *o = out_head;
  if (!o) return 0;
  tsi_view_validate(out);
  if (out->len < 5) return 0;
  memcpy(out->data, o->values, sizeof o->values);
  out_head = o->next;
  if (!out_head) out_tail = NULL;
  free(o);
  return 1;
}

enum {
  EVENT_ENDED = 1,
  EVENT_STATE = 2,
  EVENT_REQUEST = 3,
  EVENT_RENDERED = 4,
  EVENT_SUSPENDED = 5,
  EVENT_DECODED = 6,
  EVENT_AUDIOPROCESS = 7,
  EVENT_WORKLET = 8,
  EVENT_PROCESSORERROR = 9,
  EVENT_REGISTERED = 10,
  EVENT_PROCESSORDONE = 11,
};

void (*tsi_audio_decode_free)(AudioEngine *e);
void (*tsi_audio_worklet_call)(AudioWorklet *w, void (*fn)(void *), void *arg);
void (*tsi_audio_worklet_stop)(AudioEngine *e);

void tsi_audio_on_render_thread(AudioEngine *e, void (*fn)(void *), void *arg) {
  AudioWorklet *w = atomic_load_explicit(&e->worklet, memory_order_acquire);
  if (w && tsi_audio_worklet_call) {
    tsi_audio_worklet_call(w, fn, arg);
    return;
  }
  fn(arg);
}

static uint64_t engine_id(const AudioEngine *e);

static void free_node(AudioNode *node) {
  const AudioNodeOps *ops = tsi_audio_ops(node->type);
  if (ops->free) ops->free(node);
  for (int32_t p = 0; p < node->nparams; p++) tsi_audio_param_free(node->params[p]);
  free(node->nparams ? node->params[0] : NULL);
  free(node->params);
  free(node->in_heads);
  free(node->in_bus);
  free(node->out_bus);
  free(node->prev_bus);
  free(node->readers);
  free(node->out_edges.edges);
  free(node);
}

static void hold(AudioEngine *e, bool on) {
  if (e->held == on) return;
  e->held = on;
  tsi_pool_hold(e->home, on ? 1 : -1);
}

typedef struct {
  AudioEngine engine;
  uint64_t id;
  bool dying;
} EngineBox;

static uint64_t engine_id(const AudioEngine *e) { return ((const EngineBox *)(const void *)e)->id; }

static void engine_free(AudioEngine *e);

// The offline thread, once it has sent the notice it returns after.
static void offline_join(AudioEngine *e) {
  if (!e->thread_started) return;
  pthread_join(e->thread, NULL);
  e->thread_started = false;
  e->control_state = STATE_CLOSED;
}

static void bell_done(TsWork *w) {
  AudioEngine *e = (AudioEngine *)(void *)((char *)w - offsetof(AudioEngine, bell));
  EngineBox *box = (EngineBox *)(void *)e;
  atomic_store_explicit(&e->rung, false, memory_order_release);
  AudioNotice *list = atomic_exchange_explicit(&e->notices, NULL, memory_order_acquire);
  AudioNotice *order = NULL;
  while (list) {
    AudioNotice *next = list->next;
    list->next = order;
    order = list;
    list = next;
  }
  const double id = (double)box->id;
  while (order) {
    AudioNotice *n = order;
    order = n->next;
    switch (n->kind) {
      case NOTICE_GARBAGE: {
        AudioGarbage *g = (AudioGarbage *)(void *)n;
        bool embedded = g->embedded;
        if (g->free) g->free(g->ptr);
        if (!embedded) free(g);
        break;
      }
      case NOTICE_NODE_GONE: {
        AudioNode *node = (AudioNode *)(void *)((char *)n - offsetof(AudioNode, gone_notice));
        free_node(node);
        break;
      }
      case NOTICE_ENDED: {
        AudioNode *node = (AudioNode *)(void *)((char *)n - offsetof(AudioNode, ended));
        emit(EVENT_ENDED, id, (double)node->id, 0, 0);
        break;
      }
      case NOTICE_REQUEST: {
        AudioRequest *r = (AudioRequest *)(void *)n;
        tsi_pool_hold(e->home, -1);
        if (r->op == STATE_SUSPENDED || r->op == STATE_CLOSED) hold(e, false);
        // A closed context gives its device back, which is what `close()`
        // is for: the render thread has stopped rendering and will not start
        // again, so the device and its thread are nobody's.
        if (r->op == STATE_CLOSED && e->device) {
          if (e->device->close) e->device->close(e);
          e->device = NULL;
        }
        if (r->op == STATE_CLOSED && e->offline) offline_join(e);
        e->control_state = r->op;
        emit(EVENT_REQUEST, id, r->id, r->op, r->ok ? 1 : 0);
        free(r);
        break;
      }
      case NOTICE_STATE: {
        emit(EVENT_STATE, id, atomic_load_explicit(&e->state, memory_order_acquire), 0, 0);
        break;
      }
      case NOTICE_RENDERED: {
        AudioChunk *chunk = (AudioChunk *)(void *)n;
        if (chunk->last) offline_join(e);
        if (--e->owed == 0) hold(e, false);
        tsi_audio_data_release(chunk->data);
        free(chunk);
        emit(EVENT_RENDERED, id, 0, 0, 0);
        break;
      }
      case NOTICE_SUSPENDED: {
        AudioRequest *r = (AudioRequest *)(void *)n;
        emit(EVENT_SUSPENDED, id, r->id, r->time, 0);
        free(r);
        break;
      }
      case NOTICE_SCRIPT: {
        AudioScriptNotice *s = (AudioScriptNotice *)(void *)n;
        emit(EVENT_AUDIOPROCESS, id, (double)s->node, s->buffer, 0);
        atomic_store_explicit(&s->pending, false, memory_order_release);
        break;
      }
      case NOTICE_PROCESSOR_ERROR: {
        AudioProcessorNotice *p = (AudioProcessorNotice *)(void *)n;
        emit(EVENT_PROCESSORERROR, id, (double)p->node, 0, 0);
        break;
      }
      case NOTICE_PROCESSOR_DONE: {
        AudioProcessorNotice *p = (AudioProcessorNotice *)(void *)n;
        emit(EVENT_PROCESSORDONE, id, (double)p->node, 0, 0);
        break;
      }
      case NOTICE_REGISTERED: {
        AudioRegisteredNotice *r = (AudioRegisteredNotice *)(void *)n;
        emit(EVENT_REGISTERED, id, r->count, 0, 0);
        free(r);
        break;
      }
      // A module the worklet ran, 1, or a specifier nothing was compiled
      // under, 2.
      case NOTICE_WORKLET: {
        AudioWorkletNotice *added = (AudioWorkletNotice *)(void *)n;
        tsi_pool_hold(e->home, -1);
        emit(EVENT_WORKLET, id, added->id, added->missing ? 2 : 1, 0);
        free(added->run);
        break;
      }
      default: break;
    }
  }
  if (box->dying && !atomic_load_explicit(&e->notices, memory_order_acquire)) engine_free(e);
}

static AudioEngine *engine_of(TsAudioValue *value) {
  if (!value || (void *)value == tsi_null || value->type != AUDIO_CONTEXT)
    tsi_throw_named("TypeError", "not an audio context");
  return value->u.engine;
}

static AudioNode *node_of(TsAudioValue *value) {
  if (!value || (void *)value == tsi_null || value->type != AUDIO_NODE)
    tsi_throw_named("TypeError", "not an AudioNode");
  return value->u.node;
}

static void free_engine_value(TsAudioValue *value);

static void node_array_grow(AudioEngine *e, AudioMsg *m) {
  if (e->nnodes_control < e->node_cap_control) return;
  int32_t cap = e->node_cap_control ? e->node_cap_control * 2 : 64;
  m->p1 = zalloc((size_t)cap * 2 * sizeof(AudioNode *));
  m->p2 = tsi_audio_garbage(free, NULL);
  m->i0 = cap;
  e->node_cap_control = cap;
}

// Enough pooled channels that a graph of this size renders its first quantum
// without the render thread having to ask for more.
static void pool_reserve(AudioEngine *e, int32_t channels) {
  e->pool_wanted += channels;
  int32_t more = e->pool_wanted - e->pool_given;
  if (more < 16) return;
  float **buffers = zalloc((size_t)more * sizeof *buffers);
  for (int32_t i = 0; i < more; i++) {
    buffers[i] = buffer_new(e);
    if (!buffers[i]) {
      more = i;
      break;
    }
  }
  AudioMsg *m = tsi_audio_msg(e, MSG_BUFFERS);
  m->p0 = buffers;
  m->p1 = tsi_audio_garbage(free, buffers);
  m->i0 = more;
  tsi_audio_send(e, m);
  e->pool_given += more;
}

static AudioNode *node_alloc(AudioEngine *e, int32_t type, int32_t inputs, int32_t outputs,
                             int32_t nparams) {
  AudioNode *node = zalloc(sizeof *node);
  node->engine = e;
  node->type = type;
  node->inputs = inputs;
  node->outputs = outputs;
  node->id = e->next_id++;
  node->in_heads = zalloc((size_t)(inputs ? inputs : 1) * sizeof *node->in_heads);
  node->in_bus = zalloc((size_t)(inputs ? inputs : 1) * sizeof *node->in_bus);
  node->out_bus = zalloc((size_t)(outputs ? outputs : 1) * sizeof *node->out_bus);
  node->prev_bus = zalloc((size_t)(outputs ? outputs : 1) * sizeof *node->prev_bus);
  node->readers = zalloc((size_t)(outputs ? outputs : 1) * sizeof *node->readers);
  // Silence until the node first renders, which is what a reader that gets
  // there first, or a cycle reading last quantum's output, sees.
  for (int32_t o = 0; o < outputs; o++) {
    node->out_bus[o] = (AudioBus){.channels = 1, .silent = true, .ch = {e->zeros}};
    node->prev_bus[o] = (AudioBus){.channels = 1, .silent = true, .ch = {e->zeros}};
  }
  node->nparams = nparams;
  if (nparams) {
    node->params = zalloc((size_t)nparams * sizeof *node->params);
    AudioParam *storage = zalloc((size_t)nparams * sizeof *storage);
    for (int32_t p = 0; p < nparams; p++) node->params[p] = &storage[p];
  }
  node->sched.stop = -1;
  node->channel_count = 2;
  return node;
}

static void node_add(AudioEngine *e, AudioNode *node) {
  node->r_channel_count = node->channel_count;
  node->r_channel_mode = node->channel_mode;
  node->r_interpretation = node->interpretation;
  AudioMsg *m = tsi_audio_msg(e, MSG_ADD_NODE);
  m->p0 = node;
  node_array_grow(e, m);
  e->nnodes_control++;
  tsi_audio_send(e, m);
  pool_reserve(e, node->outputs * 2 + node->inputs * 2);
}

static const float FLT_BIG = 3.40282347e38f;

typedef struct {
  float def, min, max;
  bool a_rate, fixed;
} ParamSpec;

// Every node type's parameters: default, nominal range and rate, which are
// the standard's; a range written in terms of Nyquist is filled in below.
static int32_t param_specs(int32_t type, float nyquist, double max_delay, ParamSpec *out) {
  const float detune_max = 153600.0f;
  switch (type) {
    case NODE_GAIN: out[0] = (ParamSpec){1, -FLT_BIG, FLT_BIG, true, false}; return 1;
    case NODE_OSCILLATOR:
      out[0] = (ParamSpec){440, -nyquist, nyquist, true, false};
      out[1] = (ParamSpec){0, -detune_max, detune_max, true, false};
      return 2;
    case NODE_CONSTANT: out[0] = (ParamSpec){1, -FLT_BIG, FLT_BIG, true, false}; return 1;
    case NODE_BUFFER_SOURCE:
      out[0] = (ParamSpec){1, -FLT_BIG, FLT_BIG, false, true};
      out[1] = (ParamSpec){0, -FLT_BIG, FLT_BIG, false, true};
      return 2;
    case NODE_BIQUAD:
      out[0] = (ParamSpec){350, 0, nyquist, true, false};
      out[1] = (ParamSpec){0, -detune_max, detune_max, true, false};
      out[2] = (ParamSpec){1, -FLT_BIG, FLT_BIG, true, false};
      out[3] = (ParamSpec){0, -FLT_BIG, 1541.27560f, true, false};
      return 4;
    case NODE_DELAY: out[0] = (ParamSpec){0, 0, (float)max_delay, true, false}; return 1;
    case NODE_STEREO_PANNER: out[0] = (ParamSpec){0, -1, 1, true, false}; return 1;
    case NODE_PANNER:
      for (int32_t i = 0; i < 6; i++) out[i] = (ParamSpec){0, -FLT_BIG, FLT_BIG, true, false};
      out[3].def = 1;
      return 6;
    case NODE_COMPRESSOR:
      out[0] = (ParamSpec){-24, -100, 0, false, true};
      out[1] = (ParamSpec){30, 0, 40, false, true};
      out[2] = (ParamSpec){12, 1, 20, false, true};
      out[3] = (ParamSpec){0.003f, 0, 1, false, true};
      out[4] = (ParamSpec){0.25f, 0, 1, false, true};
      return 5;
    case NODE_LISTENER:
      for (int32_t i = 0; i < 9; i++) out[i] = (ParamSpec){0, -FLT_BIG, FLT_BIG, true, false};
      out[5].def = -1;
      out[7].def = 1;
      return 9;
    default: return 0;
  }
}

void tsi_audio_ops_init(AudioNode *node, AudioEngine *e, const double *args);

static void context_free_value(TsAudioValue *value);

TsAudioValue *ts_audio_context_new(int32_t offline, double channels, double length, double rate,
                                   double quantum) {
  tsi_audio_free_engine_value = free_engine_value;
  if (!(rate >= 3000 && rate <= 768000))
    tsi_audio_throw("NotSupportedError", "sampleRate must be between 3000 and 768000");
  if (!(channels >= 1 && channels <= AUDIO_MAX_CHANNELS))
    tsi_audio_throw("NotSupportedError", "numberOfChannels must be between 1 and 32");
  if (!(quantum >= 1 && quantum <= 6 * rate))
    tsi_audio_throw("NotSupportedError", "renderSizeHint is out of range");
  TsQueue *home = tsi_loop_queue();
  if (!home) tsi_audio_throw("NotSupportedError", "the event loop could not be woken");
  EngineBox *box = zalloc(sizeof *box);
  AudioEngine *e = &box->engine;
  box->id = next_engine_id++;
  e->rate = (float)rate;
  e->quantum = (int32_t)quantum;
  e->channels = (int32_t)channels;
  e->offline = offline != 0;
  e->length = (int64_t)length;
  atomic_init(&e->frame, 0);
  atomic_init(&e->state, STATE_SUSPENDED);
  atomic_init(&e->notices, NULL);
  atomic_init(&e->rung, false);
  e->control_state = STATE_SUSPENDED;
  e->next_id = 1;
  e->home = home;
  e->bell.done = bell_done;
  queue_init(&e->queue);
  e->zeros = line_alloc((size_t)e->quantum * sizeof(float));
  memset(e->zeros, 0, (size_t)e->quantum * sizeof(float));
  pthread_mutex_init(&e->wait_lock, NULL);
  pthread_cond_init(&e->wait_cond, NULL);
  TsAudioValue *value = tsi_audio_value(AUDIO_CONTEXT, NULL);
  value->u.engine = e;
  // The destination and the listener, which every context has from its
  // first line.
  AudioNode *dest = node_alloc(e, NODE_DESTINATION, 1, 1, 0);
  dest->channel_count = e->channels;
  dest->channel_mode = CHANNEL_EXPLICIT;
  dest->interpretation = INTERPRET_SPEAKERS;
  e->destination = dest;
  node_add(e, dest);
  ParamSpec specs[9];
  int32_t n = param_specs(NODE_LISTENER, 0, 0, specs);
  AudioNode *listener = node_alloc(e, NODE_LISTENER, 0, 0, n);
  for (int32_t p = 0; p < n; p++)
    tsi_audio_param_init(listener->params[p], listener, e, specs[p].def, specs[p].min, specs[p].max,
                         specs[p].a_rate, specs[p].fixed);
  e->listener_control = listener;
  node_add(e, listener);
  return value;
}

double ts_audio_context_id(TsAudioValue *value) { return (double)engine_id(engine_of(value)); }
double ts_audio_context_rate(TsAudioValue *value) { return (double)engine_of(value)->rate; }
double ts_audio_context_quantum(TsAudioValue *value) { return engine_of(value)->quantum; }
double ts_audio_context_time(TsAudioValue *value) { return tsi_audio_now(engine_of(value)); }
double ts_audio_context_frame(TsAudioValue *value) {
  return (double)atomic_load_explicit(&engine_of(value)->frame, memory_order_relaxed);
}
double ts_audio_context_state(TsAudioValue *value) { return engine_of(value)->control_state; }

double ts_audio_context_latency(TsAudioValue *value) {
  AudioEngine *e = engine_of(value);
  if (e->device && e->device->latency) return e->device->latency(e);
  return 0;
}

// A state the program asked for, which the render thread takes up at the top
// of its next quantum and acknowledges; the answer settles the promise whose
// id the TypeScript side kept.
void ts_audio_context_request(TsAudioValue *value, double state, double id) {
  AudioEngine *e = engine_of(value);
  AudioRequest *r = zalloc(sizeof *r);
  r->notice.kind = NOTICE_REQUEST;
  r->op = (int32_t)state;
  r->id = id;
  tsi_pool_hold(e->home, 1);
  if (r->op == STATE_RUNNING) hold(e, true);
  if (e->device && e->device->pause && r->op == STATE_RUNNING) e->device->pause(e, false);
  AudioMsg *m = tsi_audio_msg(e, MSG_REQUEST);
  m->p0 = r;
  tsi_audio_send(e, m);
}

// ---- the null sink --------------------------------------------------------------------------------
//
// A context with nowhere to play: `sinkId: { type: "none" }`, or a machine
// with no output device. It renders on a thread of its own at the rate the
// hardware would have asked, and throws the samples away, which keeps
// `currentTime`, `ended` and every scheduled change on the clock a program
// wrote them against.

#include <time.h>

typedef struct {
  AudioEngine *e;
  float **planes;
} SinkQuantum;

static void sink_quantum(void *arg) {
  SinkQuantum *s = arg;
  tsi_audio_render(s->e, s->planes, s->e->channels);
}

static void *sink_main(void *arg) {
  AudioEngine *e = arg;
  float *planes[AUDIO_MAX_CHANNELS];
  for (int32_t c = 0; c < e->channels; c++) planes[c] = line_alloc((size_t)e->quantum * sizeof(float));
  struct timespec next;
  clock_gettime(CLOCK_MONOTONIC, &next);
  const int64_t step = (int64_t)((double)e->quantum * 1e9 / (double)e->rate);
  SinkQuantum quantum = {e, planes};
  while (!atomic_load_explicit(&e->sink_stop, memory_order_acquire)) {
    tsi_audio_on_render_thread(e, sink_quantum, &quantum);
    int64_t ns = next.tv_nsec + step;
    next.tv_sec += (time_t)(ns / 1000000000);
    next.tv_nsec = (long)(ns % 1000000000);
#if defined(__APPLE__)
    // No `clock_nanosleep` on Darwin: sleep what is left of the quantum, so a
    // late wakeup still shortens the next one and the clock does not drift.
    struct timespec now, left;
    clock_gettime(CLOCK_MONOTONIC, &now);
    int64_t wait = (int64_t)(next.tv_sec - now.tv_sec) * 1000000000 + (next.tv_nsec - now.tv_nsec);
    if (wait > 0) {
      left.tv_sec = (time_t)(wait / 1000000000);
      left.tv_nsec = (long)(wait % 1000000000);
      nanosleep(&left, NULL);
    }
#else
    clock_nanosleep(CLOCK_MONOTONIC, TIMER_ABSTIME, &next, NULL);
#endif
  }
  for (int32_t c = 0; c < e->channels; c++) free(planes[c]);
  return NULL;
}

static bool sink_open(AudioEngine *e) {
  atomic_store(&e->sink_stop, false);
  tsi_threads_will_start();
  if (pthread_create(&e->thread, NULL, sink_main, e) != 0) return false;
  e->thread_started = true;
  return true;
}

static void sink_close(AudioEngine *e) {
  if (!e->thread_started) return;
  atomic_store(&e->sink_stop, true);
  pthread_join(e->thread, NULL);
  e->thread_started = false;
}

static const AudioDeviceOps null_sink = {.open = sink_open, .close = sink_close};

// The context plays to nothing, on its own clock.
void ts_audio_sink_none(TsAudioValue *value) {
  AudioEngine *e = engine_of(value);
  if (e->device) return;
  if (!sink_open(e)) tsi_audio_throw("NotSupportedError", "could not start the rendering thread");
  e->device = &null_sink;
}

// Which device the context plays to, for `audio_device.c`.
void tsi_audio_attach(AudioEngine *e, const AudioDeviceOps *ops) { e->device = ops; }

// `setSinkId`'s first half: whatever the context plays to, stopped, so the
// next sink can be opened in its place.
void ts_audio_device_close(TsAudioValue *value) {
  AudioEngine *e = engine_of(value);
  if (!e->device) return;
  if (e->device->close) e->device->close(e);
  e->device = NULL;
}

AudioEngine *tsi_audio_engine_of(TsAudioValue *value) { return engine_of(value); }

// ---- offline rendering --------------------------------------------------------------------------

// Up to this many quanta per handoff to a worklet, so its thread turns its
// loop between batches and a message to a processor arrives mid-render, as it
// does in Chrome's offline worklet, without a handoff per quantum.
#define OFFLINE_BATCH 32

typedef struct {
  AudioEngine *e;
  float **scratch;
  AudioChunk *chunk;
  // Frames of `chunk` rendered so far.
  int64_t done;
  // Set where the batch stopped at a suspension the program scheduled.
  AudioRequest *suspended;
} OfflineBatch;

// Quanta until the buffer is full, a suspension, `close()`, or the batch's
// budget, whichever is first. A suspension stops the batch before its
// quantum runs, and the offline thread waits out the `resume()` outside it.
static void offline_batch(void *arg) {
  OfflineBatch *b = arg;
  AudioEngine *e = b->e;
  AudioData *out = b->chunk->data;
  const int32_t n = e->quantum;
  float *planes[AUDIO_MAX_CHANNELS];
  for (int32_t k = 0; k < OFFLINE_BATCH; k++) {
    if (b->done >= out->length || atomic_load_explicit(&e->offline_stop, memory_order_acquire)) return;
    drain_messages(e);
    int64_t frame = atomic_load_explicit(&e->frame, memory_order_relaxed);
    if (e->suspends && e->suspends->frame <= frame) {
      b->suspended = e->suspends;
      e->suspends = (AudioRequest *)(void *)b->suspended->notice.next;
      return;
    }
    int64_t left = out->length - b->done;
    bool whole = left >= n;
    for (int32_t c = 0; c < e->channels; c++) planes[c] = whole ? out->ch[c] + b->done : b->scratch[c];
    tsi_audio_render(e, planes, e->channels);
    if (!whole)
      for (int32_t c = 0; c < e->channels; c++)
        memcpy(out->ch[c] + b->done, b->scratch[c], (size_t)left * sizeof(float));
    b->done += whole ? n : left;
  }
}

// Renders each buffer `startRendering` hands it, in order, and waits for the
// next between them. It returns once the context's length has been rendered,
// or on `close()`, which stops it between two quanta and leaves the buffers
// after that unrendered.
static void *offline_main(void *arg) {
  AudioEngine *e = arg;
  const int32_t n = e->quantum;
  float *scratch[AUDIO_MAX_CHANNELS];
  for (int32_t c = 0; c < e->channels; c++) scratch[c] = line_alloc((size_t)n * sizeof(float));
  e->r_running = true;
  atomic_store_explicit(&e->state, STATE_RUNNING, memory_order_release);
  OfflineBatch batch = {e, scratch, NULL, 0, NULL};
  AudioChunk *last = NULL;
  for (;;) {
    pthread_mutex_lock(&e->wait_lock);
    while (!e->chunks && !atomic_load_explicit(&e->offline_stop, memory_order_acquire))
      pthread_cond_wait(&e->wait_cond, &e->wait_lock);
    AudioChunk *chunk = atomic_load_explicit(&e->offline_stop, memory_order_acquire) ? NULL : e->chunks;
    pthread_mutex_unlock(&e->wait_lock);
    if (!chunk) break;
    batch.chunk = chunk;
    batch.done = 0;
    while (batch.done < chunk->data->length && !atomic_load_explicit(&e->offline_stop, memory_order_acquire)) {
      batch.suspended = NULL;
      tsi_audio_on_render_thread(e, offline_batch, &batch);
      // A suspension the program scheduled for this quantum stops the render
      // here, before the quantum runs, until `resume()` releases it.
      if (batch.suspended) {
        AudioRequest *r = batch.suspended;
        pthread_mutex_lock(&e->wait_lock);
        e->resumed = false;
        r->notice.kind = NOTICE_SUSPENDED;
        tsi_audio_notice(e, &r->notice);
        while (!e->resumed && !atomic_load_explicit(&e->offline_stop, memory_order_acquire))
          pthread_cond_wait(&e->wait_cond, &e->wait_lock);
        pthread_mutex_unlock(&e->wait_lock);
      }
    }
    if (batch.done < chunk->data->length) break;
    pthread_mutex_lock(&e->wait_lock);
    e->chunks = chunk->next;
    pthread_mutex_unlock(&e->wait_lock);
    e->rendered_frames += chunk->data->length;
    chunk->notice.kind = NOTICE_RENDERED;
    if (e->length > 0 && e->rendered_frames >= e->length) {
      last = chunk;
      break;
    }
    tsi_audio_notice(e, &chunk->notice);
  }
  for (int32_t c = 0; c < e->channels; c++) free(scratch[c]);
  e->r_running = false;
  atomic_store_explicit(&e->state, STATE_CLOSED, memory_order_release);
  // The last buffer's notice goes before `close()` can be answered, so a
  // buffer that was rendered is never rejected as unrendered. The control
  // thread joins this one on either notice, and the join waits for the
  // return, so the engine is still there for everything between.
  if (last) {
    last->last = true;
    tsi_audio_notice(e, &last->notice);
  }
  pthread_mutex_lock(&e->wait_lock);
  AudioRequest *closing = e->closing;
  e->closing = NULL;
  e->offline_done = true;
  pthread_mutex_unlock(&e->wait_lock);
  if (closing) tsi_audio_notice(e, &closing->notice);
  return NULL;
}

// A buffer for the offline thread to render next, which TypeScript made
// and sized: an `AudioBuffer`, so a length it cannot have is refused there
// with the constructor's own error.
void ts_audio_offline_start(TsAudioValue *value, TsAudioValue *buffer) {
  AudioEngine *e = engine_of(value);
  if (!buffer || (void *)buffer == tsi_null || buffer->type != AUDIO_DATA)
    tsi_throw_named("TypeError", "not an AudioBuffer's data");
  if (!e->thread_started) {
    tsi_threads_will_start();
    if (pthread_create(&e->thread, NULL, offline_main, e) != 0)
      tsi_audio_throw("NotSupportedError", "could not start the rendering thread");
    e->thread_started = true;
  }
  AudioChunk *chunk = zalloc(sizeof *chunk);
  chunk->data = buffer->u.data;
  tsi_audio_data_retain(chunk->data);
  pthread_mutex_lock(&e->wait_lock);
  AudioChunk **slot = &e->chunks;
  while (*slot) slot = &(*slot)->next;
  *slot = chunk;
  pthread_cond_signal(&e->wait_cond);
  pthread_mutex_unlock(&e->wait_lock);
  e->owed++;
  hold(e, true);
  e->control_state = STATE_RUNNING;
}

// `close()`: the offline thread stops between two quanta and answers with
// the request, the way a realtime context's render thread does. A context
// that never rendered, or has already rendered its length, has no thread to
// ask, and is answered at once.
void ts_audio_offline_close(TsAudioValue *value, double id) {
  AudioEngine *e = engine_of(value);
  AudioRequest *r = zalloc(sizeof *r);
  r->notice.kind = NOTICE_REQUEST;
  r->op = STATE_CLOSED;
  r->id = id;
  r->ok = true;
  tsi_pool_hold(e->home, 1);
  pthread_mutex_lock(&e->wait_lock);
  bool answered = !e->thread_started || e->offline_done;
  if (!answered) {
    e->closing = r;
    atomic_store_explicit(&e->offline_stop, true, memory_order_release);
    pthread_cond_signal(&e->wait_cond);
  }
  pthread_mutex_unlock(&e->wait_lock);
  if (answered) tsi_audio_notice(e, &r->notice);
}

// A suspension at `frame`, which the TypeScript side has already quantized
// and checked against the frames rendered so far and the ones already
// scheduled.
void ts_audio_offline_suspend(TsAudioValue *value, double frame, double id) {
  AudioEngine *e = engine_of(value);
  AudioRequest *r = zalloc(sizeof *r);
  r->notice.kind = NOTICE_SUSPENDED;
  r->id = id;
  r->frame = (int64_t)frame;
  r->time = frame / (double)e->rate;
  AudioMsg *m = tsi_audio_msg(e, MSG_SET + 100);
  m->p1 = r;
  tsi_audio_send(e, m);
}

void ts_audio_offline_resume(TsAudioValue *value) {
  AudioEngine *e = engine_of(value);
  pthread_mutex_lock(&e->wait_lock);
  e->resumed = true;
  pthread_cond_signal(&e->wait_cond);
  pthread_mutex_unlock(&e->wait_lock);
}

// ---- nodes, on the control thread ---------------------------------------------------------------

void *tsi_audio_iir_state(const double *ff, int32_t nff, const double *fb, int32_t nfb, float rate,
                          int32_t quantum);

static TsAudioValue *node_create(TsAudioValue *context, int32_t t, double a, double b, double c,
                                 void *state);

TsAudioValue *ts_audio_node_new(TsAudioValue *context, double type, double a, double b, double c) {
  return node_create(context, (int32_t)type, a, b, c, NULL);
}

// An IIR filter, whose coefficients have to be in its state before the
// render thread first sees the node. TypeScript has checked the counts, the
// first feedback coefficient and that some feedforward one is not zero.
TsAudioValue *ts_audio_iir_new(TsAudioValue *context, TsArray *feedforward, TsArray *feedback) {
  AudioEngine *e = engine_of(context);
  tsi_view_validate(feedforward);
  tsi_view_validate(feedback);
  void *state = tsi_audio_iir_state((const double *)(const void *)feedforward->data,
                                    (int32_t)feedforward->len,
                                    (const double *)(const void *)feedback->data,
                                    (int32_t)feedback->len, e->rate, e->quantum);
  return node_create(context, NODE_IIR, 0, 0, 0, state);
}

static TsAudioValue *node_create(TsAudioValue *context, int32_t t, double a, double b, double c,
                                 void *state) {
  AudioEngine *e = engine_of(context);
  ParamSpec specs[9];
  const int32_t nparams = param_specs(t, e->rate / 2, a, specs);
  int32_t inputs = 1, outputs = 1;
  switch (t) {
    case NODE_OSCILLATOR:
    case NODE_CONSTANT:
    case NODE_BUFFER_SOURCE: inputs = 0; break;
    case NODE_SPLITTER: outputs = (int32_t)a; break;
    case NODE_MERGER: inputs = (int32_t)a; break;
    default: break;
  }
  AudioNode *node = node_alloc(e, t, inputs, outputs, nparams);
  for (int32_t p = 0; p < nparams; p++)
    tsi_audio_param_init(node->params[p], node, e, specs[p].def, specs[p].min, specs[p].max,
                         specs[p].a_rate, specs[p].fixed);
  const double args[3] = {a, b, c};
  node->state = state;
  tsi_audio_ops_init(node, e, args);
  node_add(e, node);
  TsAudioValue *value = tsi_audio_value(AUDIO_NODE, context);
  value->u.node = node;
  return value;
}

TsAudioValue *tsi_audio_node_custom(TsAudioValue *context, int32_t type, int32_t inputs,
                                    int32_t outputs, int32_t nparams, const double *params,
                                    void *state) {
  AudioEngine *e = engine_of(context);
  AudioNode *node = node_alloc(e, type, inputs, outputs, nparams);
  for (int32_t p = 0; p < nparams; p++) {
    const double *d = params + 4 * p;
    tsi_audio_param_init(node->params[p], node, e, (float)d[0], (float)d[1], (float)d[2],
                         d[3] == 0, false);
  }
  node->state = state;
  const double args[3] = {0, 0, 0};
  tsi_audio_ops_init(node, e, args);
  node_add(e, node);
  TsAudioValue *value = tsi_audio_value(AUDIO_NODE, context);
  value->u.node = node;
  return value;
}

TsAudioValue *ts_audio_destination(TsAudioValue *context) {
  TsAudioValue *value = tsi_audio_value(AUDIO_NODE, context);
  value->u.node = engine_of(context)->destination;
  return value;
}

TsAudioValue *ts_audio_listener(TsAudioValue *context) {
  TsAudioValue *value = tsi_audio_value(AUDIO_NODE, context);
  value->u.node = engine_of(context)->listener_control;
  return value;
}

double ts_audio_node_id(TsAudioValue *value) { return (double)node_of(value)->id; }
double ts_audio_node_inputs(TsAudioValue *value) { return node_of(value)->inputs; }
double ts_audio_node_outputs(TsAudioValue *value) { return node_of(value)->outputs; }

TsAudioValue *ts_audio_node_param(TsAudioValue *node, double index) {
  AudioNode *n = node_of(node);
  if (!(index >= 0 && index < n->nparams)) tsi_throw_named("RangeError", "no such AudioParam");
  TsAudioValue *value = tsi_audio_value(AUDIO_PARAM, node);
  value->u.param = n->params[(int32_t)index];
  return value;
}

// A value from a node's options rather than a program's assignment: the
// intrinsic value, clamped, with no automation event, which is what Chrome's
// `setInitialValue` does.
void ts_audio_param_init_value(TsAudioValue *param, double v) {
  if (!param || param->type != AUDIO_PARAM) tsi_throw_named("TypeError", "not an AudioParam");
  AudioParam *p = param->u.param;
  float f = (float)v;
  if (f < p->min) f = p->min;
  if (f > p->max) f = p->max;
  atomic_store_explicit(&p->intrinsic, f, memory_order_relaxed);
  p->last = f;
}

static void edges_add(AudioNode *node, AudioEdge *edge) {
  if (node->out_edges.n == node->out_edges.cap) {
    int32_t cap = node->out_edges.cap ? node->out_edges.cap * 2 : 4;
    AudioEdge **edges = realloc(node->out_edges.edges, (size_t)cap * sizeof *edges);
    if (!edges) tsi_audio_throw("NotSupportedError", "not enough memory for the connection");
    node->out_edges.edges = edges;
    node->out_edges.cap = cap;
  }
  node->out_edges.edges[node->out_edges.n++] = edge;
}

static void edge_remove_at(AudioNode *node, int32_t i) {
  AudioEngine *e = node->engine;
  AudioEdge *edge = node->out_edges.edges[i];
  node->out_edges.edges[i] = node->out_edges.edges[--node->out_edges.n];
  AudioMsg *m = tsi_audio_msg(e, MSG_DISCONNECT);
  m->p0 = edge;
  tsi_audio_send(e, m);
}

void ts_audio_connect(TsAudioValue *from, TsAudioValue *to, double output, double input) {
  AudioNode *a = node_of(from);
  AudioNode *b = node_of(to);
  if (a->engine != b->engine)
    tsi_audio_throw("InvalidAccessError", "cannot connect to an AudioNode belonging to a different audio context");
  if (!(output >= 0 && output < a->outputs))
    tsi_audio_throw("IndexSizeError", "output index is out of range");
  if (!(input >= 0 && input < b->inputs))
    tsi_audio_throw("IndexSizeError", "input index is out of range");
  for (int32_t i = 0; i < a->out_edges.n; i++) {
    AudioEdge *edge = a->out_edges.edges[i];
    if (edge->to == b && !edge->param && edge->output == (int32_t)output && edge->input == (int32_t)input)
      return;
  }
  AudioEdge *edge = zalloc(sizeof *edge);
  edge->from = a;
  edge->to = b;
  edge->output = (int32_t)output;
  edge->input = (int32_t)input;
  edges_add(a, edge);
  AudioMsg *m = tsi_audio_msg(a->engine, MSG_CONNECT);
  m->p0 = edge;
  tsi_audio_send(a->engine, m);
}

void ts_audio_connect_param(TsAudioValue *from, TsAudioValue *param, double output) {
  AudioNode *a = node_of(from);
  if (!param || param->type != AUDIO_PARAM) tsi_throw_named("TypeError", "not an AudioParam");
  AudioParam *p = param->u.param;
  if (a->engine != p->engine)
    tsi_audio_throw("InvalidAccessError", "cannot connect to an AudioParam belonging to a different audio context");
  if (!(output >= 0 && output < a->outputs))
    tsi_audio_throw("IndexSizeError", "output index is out of range");
  for (int32_t i = 0; i < a->out_edges.n; i++) {
    AudioEdge *edge = a->out_edges.edges[i];
    if (edge->param == p && edge->output == (int32_t)output) return;
  }
  AudioEdge *edge = zalloc(sizeof *edge);
  edge->from = a;
  edge->to = p->node;
  edge->param = p;
  edge->output = (int32_t)output;
  edges_add(a, edge);
  AudioMsg *m = tsi_audio_msg(a->engine, MSG_CONNECT);
  m->p0 = edge;
  tsi_audio_send(a->engine, m);
}

// Every `disconnect` overload: `to` is a node, a parameter or nothing, and
// `output` and `input` are -1 where the call did not name them. Naming a
// connection that does not exist is an `InvalidAccessError`, and nothing is
// disconnected then.
void ts_audio_disconnect(TsAudioValue *from, TsAudioValue *to, double output, double input) {
  AudioNode *a = node_of(from);
  const int32_t out = (int32_t)output;
  const int32_t in = (int32_t)input;
  if (out >= 0 && out >= a->outputs) tsi_audio_throw("IndexSizeError", "output index is out of range");
  AudioNode *b = NULL;
  AudioParam *p = NULL;
  if (to && (void *)to != tsi_null) {
    if (to->type == AUDIO_PARAM) p = to->u.param;
    else b = node_of(to);
    if (b && in >= 0 && in >= b->inputs) tsi_audio_throw("IndexSizeError", "input index is out of range");
  }
  if (b || p) {
    bool any = false;
    for (int32_t i = 0; i < a->out_edges.n && !any; i++) {
      AudioEdge *edge = a->out_edges.edges[i];
      if (out >= 0 && edge->output != out) continue;
      if (p && edge->param != p) continue;
      if (b && (edge->param || edge->to != b)) continue;
      if (b && in >= 0 && edge->input != in) continue;
      any = true;
    }
    if (!any) tsi_audio_throw("InvalidAccessError", "the given destination is not connected");
  }
  for (int32_t i = a->out_edges.n - 1; i >= 0; i--) {
    AudioEdge *edge = a->out_edges.edges[i];
    if (out >= 0 && edge->output != out) continue;
    if (p && edge->param != p) continue;
    if (b && (edge->param || edge->to != b)) continue;
    if (b && in >= 0 && edge->input != in) continue;
    edge_remove_at(a, i);
  }
}

void ts_audio_node_channels(TsAudioValue *value, double count, double mode, double interpretation) {
  AudioNode *node = node_of(value);
  node->channel_count = (int32_t)count;
  node->channel_mode = (int32_t)mode;
  node->interpretation = (int32_t)interpretation;
  AudioMsg *m = tsi_audio_msg(node->engine, MSG_CHANNELS);
  m->p0 = node;
  m->i0 = node->channel_count;
  m->i1 = node->channel_mode;
  m->i2 = node->interpretation;
  tsi_audio_send(node->engine, m);
}

void ts_audio_node_start(TsAudioValue *value, double when, double offset, double duration,
                         int32_t grain, int32_t duration_given) {
  AudioNode *node = node_of(value);
  if (node->started) tsi_audio_throw("InvalidStateError", "cannot call start more than once.");
  if (!(when >= 0)) tsi_throw_named("RangeError", "start time must be non-negative");
  if (!(offset >= 0)) tsi_throw_named("RangeError", "offset must be non-negative");
  if (!(duration >= 0)) tsi_throw_named("RangeError", "duration must be non-negative");
  node->started = 1;
  AudioMsg *m = tsi_audio_msg(node->engine, MSG_START);
  m->p0 = node;
  m->d0 = when > tsi_audio_now(node->engine) ? when : tsi_audio_now(node->engine);
  m->d1 = offset;
  m->d2 = duration;
  m->i0 = grain != 0;
  m->i1 = duration_given != 0;
  tsi_audio_send(node->engine, m);
}

void ts_audio_node_stop(TsAudioValue *value, double when) {
  AudioNode *node = node_of(value);
  if (!node->started) tsi_audio_throw("InvalidStateError", "cannot call stop without calling start first.");
  if (!(when >= 0)) tsi_throw_named("RangeError", "stop time must be non-negative");
  AudioMsg *m = tsi_audio_msg(node->engine, MSG_STOP);
  m->p0 = node;
  m->d0 = when;
  tsi_audio_send(node->engine, m);
}

// A node-specific change: the processor's `set` reads it on the render
// thread, and `p0` of the message is the node.
void tsi_audio_node_set(AudioNode *node, int32_t field, double d0, double d1, void *p1, void *p2) {
  AudioMsg *m = tsi_audio_msg(node->engine, MSG_SET);
  m->p0 = node;
  m->i0 = field;
  m->d0 = d0;
  m->d1 = d1;
  m->p1 = p1;
  m->p2 = p2;
  tsi_audio_send(node->engine, m);
}

AudioNode *tsi_audio_node_of(TsAudioValue *value) { return node_of(value); }

// ---- teardown -----------------------------------------------------------------------------------------

static void node_dropped(TsAudioValue *value) {
  AudioNode *node = value->u.node;
  AudioEngine *e = node->engine;
  // The context's own two outlive every handle to them.
  if (node == e->destination || node == e->listener_control) return;
  // The program's list of what it connected is its own; the render thread
  // keeps the edges and frees them with the node.
  free(node->out_edges.edges);
  node->out_edges.edges = NULL;
  node->out_edges.n = 0;
  node->out_edges.cap = 0;
  AudioMsg *m = tsi_audio_msg(e, MSG_DROPPED);
  m->p0 = node;
  tsi_audio_send(e, m);
}

void tsi_audio_decoded(AudioEngine *e, double id) {
  emit(EVENT_DECODED, (double)engine_id(e), id, 0, 0);
}

static void engine_free(AudioEngine *e) {
  if (e->decoded && tsi_audio_decode_free) tsi_audio_decode_free(e);
  for (int32_t i = 0; i < e->nnodes; i++)
    for (int32_t o = 0; o < e->nodes[i]->outputs; o++) tsi_audio_bus_release(e, &e->nodes[i]->prev_bus[o]);
  for (int32_t i = 0; i < e->nnodes; i++) {
    AudioNode *node = e->nodes[i];
    for (AudioEdge *edge = node->out_head; edge;) {
      AudioEdge *next = edge->next_out;
      free(edge);
      edge = next;
    }
    free_node(node);
  }
  // A node the render thread never saw is still the control thread's.
  for (AudioMsg *m = queue_pop(&e->queue); m; m = queue_pop(&e->queue)) {
    if (m->op == MSG_ADD_NODE) free_node(m->p0);
    else if (m->op == MSG_CONNECT) free(m->p0);
    else if (m->op == MSG_REQUEST) free(m->p0);
    else if (m->op == MSG_SET + 100) free(m->p1);
    else if (m->op == MSG_BUFFERS) {
      float **buffers = m->p0;
      for (int32_t i = 0; i < m->i0; i++) buffer_free(buffers[i]);
      free(buffers);
      free(m->p1);
    }
    if (m->op == MSG_ADD_NODE && m->p1) {
      free(m->p1);
      free(m->p2);
    }
  }
  queue_free(&e->queue);
  for (int32_t i = 0; i < e->npool; i++) buffer_free(e->pool[i]);
  free(e->pool);
  free(e->nodes);
  free(e->zeros);
  for (int32_t i = 0; i < 4; i++) tsi_audio_wave_release(e->basic[i]);
  for (AudioChunk *c = e->chunks; c;) {
    AudioChunk *next = c->next;
    tsi_audio_data_release(c->data);
    free(c);
    c = next;
  }
  free(e->closing);
  for (AudioRequest *r = e->suspends; r;) {
    AudioRequest *next = (AudioRequest *)(void *)r->notice.next;
    free(r);
    r = next;
  }
  pthread_mutex_destroy(&e->wait_lock);
  pthread_cond_destroy(&e->wait_cond);
  free(e);
}

static void context_free_value(TsAudioValue *value) {
  AudioEngine *e = value->u.engine;
  EngineBox *box = (EngineBox *)(void *)e;
  if (e->device && e->device->close) e->device->close(e);
  e->device = NULL;
  if (e->thread_started) {
    // An offline thread still going, or waiting for a buffer: it stops at
    // the next quantum and is waited for.
    pthread_mutex_lock(&e->wait_lock);
    atomic_store_explicit(&e->offline_stop, true, memory_order_release);
    pthread_cond_signal(&e->wait_cond);
    pthread_mutex_unlock(&e->wait_lock);
    pthread_join(e->thread, NULL);
    e->thread_started = false;
  }
  // Nothing renders once the device and the offline thread have stopped, so
  // the worklet's thread can go, and with it what its modules bound.
  if (tsi_audio_worklet_stop) tsi_audio_worklet_stop(e);
  hold(e, false);
  if (atomic_load_explicit(&e->rung, memory_order_acquire) ||
      atomic_load_explicit(&e->notices, memory_order_acquire)) {
    box->dying = true;
    if (!atomic_load_explicit(&e->rung, memory_order_acquire)) bell_done(&e->bell);
    return;
  }
  engine_free(e);
}

static void free_engine_value(TsAudioValue *value) {
  switch (value->type) {
    case AUDIO_CONTEXT: context_free_value(value); break;
    case AUDIO_NODE: node_dropped(value); break;
    default: break;
  }
}
