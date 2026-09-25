// The Web Audio engine's shared half: what `audio.c`, the node processors,
// the parameter timeline and the device have in common.
//
// Two threads touch everything here and the split is by field, not by object.
// The control thread is the loop's: it makes every structure, validates every
// call a program makes and sends the render thread a message saying what to
// do. The render thread is the device's callback, or the thread an
// `OfflineAudioContext` renders on: it owns the graph once a node has been
// sent to it, never allocates and never frees. What it lets go of goes back
// as a notice, and the control thread frees it. `docs/design/audio.md` is why
// each part is the shape it is.
#ifndef TS_AUDIO_H
#define TS_AUDIO_H

#include "rt.h"
#include "async.h"
#include "pool.h"
#include "arraybuffer.h"

#include <pthread.h>
#include <stdatomic.h>
#include <stdbool.h>
#include <stdint.h>

enum {
  AUDIO_MAX_CHANNELS = 32,
  AUDIO_QUANTUM = 128,
  // A node has at most this many inputs or outputs: a merger or a splitter
  // takes up to `AUDIO_MAX_CHANNELS`, and a worklet node takes what it is
  // told within the same bound.
  AUDIO_MAX_PORTS = AUDIO_MAX_CHANNELS,
  AUDIO_DEAD_CURVES = 8,
};

typedef enum {
  AUDIO_CONTEXT = 1,
  AUDIO_NODE,
  AUDIO_PARAM,
  AUDIO_DATA,
  AUDIO_WAVE,
  // A processor's handle on its node, which the worklet's thread holds: it
  // counts nothing on the context, whose handle is the main thread's.
  AUDIO_PROCESSOR,
} AudioKind;

typedef struct AudioEngine AudioEngine;
typedef struct AudioWorklet AudioWorklet;
typedef struct AudioNode AudioNode;
typedef struct AudioParam AudioParam;
typedef struct AudioData AudioData;
typedef struct AudioWave AudioWave;
typedef struct AudioEdge AudioEdge;

// The counted handle every `AudioValue` in TypeScript is. A node's holds its
// context's and a parameter's holds its node's, so nothing can outlive what
// it belongs to.
typedef struct TsAudioValue {
  int32_t rc;
  int32_t kind;
  int32_t type;
  struct TsAudioValue *parent;
  union {
    AudioEngine *engine;
    AudioNode *node;
    AudioParam *param;
    AudioData *data;
    AudioWave *wave;
  } u;
} TsAudioValue;

// Frees a context, node or parameter handle. `audio.c` sets it before the
// first context is made, which is the only way one of those can exist.
extern void (*tsi_audio_free_engine_value)(TsAudioValue *value);

void ts_audio_dup(TsAudioValue *value);
void ts_audio_drop(TsAudioValue *value);
TsAudioValue *tsi_audio_value(AudioKind type, TsAudioValue *parent);
extern const TsElemOps ts_elem_audio;

// ---- sample data ----------------------------------------------------------

// An `AudioBuffer`'s samples, shared by count between the buffer and every
// node playing them.
struct AudioData {
  _Atomic int32_t refs;
  int32_t channels;
  int64_t length;
  float rate;
  float *ch[AUDIO_MAX_CHANNELS];
};

AudioData *tsi_audio_data_new(int32_t channels, int64_t length, float rate);
AudioData *tsi_audio_data_try(int32_t channels, int64_t length, float rate);
void tsi_audio_data_retain(AudioData *data);
// The control thread's release; the render thread gives its references back
// as notices instead.
void tsi_audio_data_release(AudioData *data);
TsAudioValue *tsi_audio_data_value(AudioData *data);

// A periodic wave's band-limited tables, one per pitch range, immutable once
// made and shared by count the same way.
struct AudioWave {
  _Atomic int32_t refs;
  int32_t size;
  int32_t ranges;
  float rate;
  float lowest;
  float rate_scale;
  float cents_per_range;
  float *tables;
};

AudioWave *tsi_audio_wave_new(float rate, const float *real, const float *imag, int32_t n,
                              bool normalize);
AudioWave *tsi_audio_wave_basic(float rate, int32_t shape);
void tsi_audio_wave_retain(AudioWave *wave);
void tsi_audio_wave_release(AudioWave *wave);
void tsi_audio_wave_tables(const AudioWave *wave, float frequency, const float **lower,
                           const float **higher, float *factor);

// ---- what crosses from the render thread ----------------------------------

typedef enum {
  NOTICE_ENDED = 1,
  NOTICE_NODE_GONE,
  NOTICE_GARBAGE,
  NOTICE_REQUEST,
  NOTICE_BUFFERS,
  NOTICE_RENDERED,
  NOTICE_SUSPENDED,
  NOTICE_STATE,
  NOTICE_SCRIPT,
  NOTICE_WORKLET,
  NOTICE_PROCESSOR_ERROR,
  NOTICE_REGISTERED,
  NOTICE_PROCESSOR_DONE,
} AudioNoticeKind;

// A notice is embedded in whatever it is about, so pushing one allocates
// nothing: a node carries the one that says it ended, a request is one.
typedef struct AudioNotice {
  struct AudioNotice *next;
  int32_t kind;
} AudioNotice;

// What the render thread lets go of and the control thread frees. Made on
// the control thread beside the message that will make it garbage.
// A ScriptProcessorNode's buffer filled, for TypeScript to answer: one per
// double buffer, embedded in the node's state, never pushed while pending.
typedef struct AudioScriptNotice {
  AudioNotice notice;
  uint64_t node;
  int32_t buffer;
  _Atomic bool pending;
} AudioScriptNotice;

// A processor that threw, for its node's `processorerror`, or one that has
// finished, after which nothing on the main thread need hold its node.
typedef struct AudioProcessorNotice {
  AudioNotice notice;
  uint64_t node;
} AudioProcessorNotice;

// A processor registered on the worklet's thread, which the main thread sees
// when this reaches it: `count` is how many had been by then.
typedef struct AudioRegisteredNotice {
  AudioNotice notice;
  int32_t count;
} AudioRegisteredNotice;

// A worklet module evaluated, or found not to be one the compiler compiled,
// for the promise `addModule` answered.
typedef struct AudioWorkletNotice {
  AudioNotice notice;
  double id;
  bool missing;
  void *run;
} AudioWorkletNotice;

// A `startRendering` call's buffer, rendered after every one asked for
// before it, and the notice that says it is full. `last` is the render's
// final one, sent as its thread returns.
typedef struct AudioChunk {
  AudioNotice notice;
  AudioData *data;
  struct AudioChunk *next;
  bool last;
} AudioChunk;

typedef struct AudioGarbage {
  AudioNotice notice;
  void (*free)(void *);
  void *ptr;
  // Inside what it frees, as an edge's is: freeing `ptr` frees this too.
  bool embedded;
} AudioGarbage;

AudioGarbage *tsi_audio_garbage(void (*free)(void *), void *ptr);

// A promise the control thread is waiting on the render thread for:
// `resume()`, `suspend()`, `close()` and an offline `suspend(t)`. The id is
// the TypeScript side's, which keeps the promise.
typedef struct AudioRequest {
  AudioNotice notice;
  int32_t op;
  double id;
  double time;
  int64_t frame;
  bool ok;
} AudioRequest;

// ---- control messages -----------------------------------------------------

typedef enum {
  MSG_ADD_NODE = 1,
  MSG_CONNECT,
  MSG_DISCONNECT,
  MSG_DROPPED,
  MSG_START,
  MSG_STOP,
  MSG_CHANNELS,
  MSG_SET,
  MSG_BUFFERS,
  MSG_REQUEST,
} AudioMsgOp;

typedef struct AudioMsg {
  struct AudioMsg *_Atomic next;
  int32_t op;
  int32_t i0, i1, i2;
  double d0, d1, d2;
  void *p0, *p1, *p2;
} AudioMsg;

// Single producer, single consumer and unbounded. The consumer only reads and
// moves its cursor; the producer reuses the nodes the cursor has passed, so
// neither side waits and the render thread never frees one.
typedef struct {
  AudioMsg *head;
  AudioMsg *first;
  AudioMsg *seen;
  AudioMsg *_Atomic tail;
} AudioQueue;

// ---- buses -----------------------------------------------------------------

// A render quantum's worth of channels. The storage is borrowed from the
// engine's pool for as long as a reader needs it; a silent bus may point at
// nothing at all.
typedef struct {
  float *ch[AUDIO_MAX_CHANNELS];
  int32_t channels;
  bool silent;
} AudioBus;

enum {
  CHANNEL_MAX = 0,
  CHANNEL_CLAMPED_MAX,
  CHANNEL_EXPLICIT,
};

enum {
  INTERPRET_SPEAKERS = 0,
  INTERPRET_DISCRETE,
};

// ---- parameters ------------------------------------------------------------

typedef enum {
  EVENT_SET_VALUE = 0,
  EVENT_LINEAR,
  EVENT_EXPONENTIAL,
  EVENT_SET_TARGET,
  EVENT_CURVE,
  EVENT_CURVE_END,
  EVENT_CANCEL,
  EVENT_NONE,
} AudioEventType;

typedef struct AudioEvent {
  int32_t type;
  float value;
  double time;
  float initial;
  double call_time;
  double constant;
  double duration;
  float *curve;
  int32_t curve_len;
  double curve_rate;
  float curve_end;
  // A cancel-and-hold's saved ramp, which the timeline continues until the
  // hold time as though nothing had been cancelled.
  int32_t saved_type;
  float saved_value;
  double saved_time;
  bool has_cancelled_value;
  // Made by an automation call and not yet seen by the render thread, whose
  // clock may already be past its time.
  bool fresh;
} AudioEvent;

struct AudioParam {
  AudioNode *node;
  AudioEngine *engine;
  // The timeline, which the control thread writes under the lock and the
  // render thread reads under a try: a render quantum that finds it held
  // uses the last value, exactly as Chrome's does.
  atomic_flag lock;
  AudioEvent *events;
  int32_t nevents;
  int32_t cap;
  // `[[current value]]`, which the render thread writes each quantum and
  // the control thread reads for `value`.
  _Atomic float intrinsic;
  float default_value;
  float min;
  float max;
  // Render thread.
  bool a_rate;
  bool fixed_rate;
  AudioEdge *inputs;
  float *values;
  bool constant;
  float last;
  // Curves the render thread dropped from the timeline, which the control
  // thread frees when it next takes the lock.
  float *dead[AUDIO_DEAD_CURVES];
  int32_t ndead;
};

void tsi_audio_param_init(AudioParam *p, AudioNode *node, AudioEngine *engine, float def,
                          float min, float max, bool a_rate, bool fixed_rate);
void tsi_audio_param_free(AudioParam *p);
// This quantum's values: `constant` with the one value in `last`, or one per
// frame in `values`.
void tsi_audio_param_render(AudioParam *p, AudioEngine *e);
bool tsi_audio_param_automated(AudioParam *p, AudioEngine *e);
float tsi_audio_param_final(const AudioParam *p);

// ---- the graph ---------------------------------------------------------------

typedef enum {
  NODE_DESTINATION = 1,
  NODE_GAIN,
  NODE_OSCILLATOR,
  NODE_CONSTANT,
  NODE_BUFFER_SOURCE,
  NODE_BIQUAD,
  NODE_IIR,
  NODE_DELAY,
  NODE_STEREO_PANNER,
  NODE_PANNER,
  NODE_SPLITTER,
  NODE_MERGER,
  NODE_WAVESHAPER,
  NODE_COMPRESSOR,
  NODE_CONVOLVER,
  NODE_ANALYSER,
  NODE_SCRIPT,
  NODE_WORKLET,
  NODE_LISTENER,
} AudioNodeType;

// One connection. The records are linked into both ends' lists by the render
// thread; the control thread keeps its own list for what `disconnect`
// validates against and never reads these links.
struct AudioEdge {
  AudioNode *from;
  AudioNode *to;
  AudioParam *param;
  int32_t output;
  int32_t input;
  AudioEdge *next_out;
  AudioEdge *next_in;
  // An edge back into a node still being walked, which reads what that node
  // made last quantum: Chrome's pull model, where a node met again inside a
  // cycle answers with the output it already has.
  bool stale;
  AudioGarbage garbage;
};

typedef enum {
  SOURCE_UNSCHEDULED = 0,
  SOURCE_SCHEDULED,
  SOURCE_PLAYING,
  SOURCE_FINISHED,
} AudioSourceState;

typedef struct {
  double start;
  double stop;
  int32_t state;
  // AudioBufferSourceNode's grain.
  double offset;
  double duration;
  bool grain;
  bool duration_given;
} AudioSchedule;

struct AudioNode {
  AudioEngine *engine;
  int32_t type;
  int32_t inputs;
  int32_t outputs;
  // Control thread: what a program sees and what `disconnect` checks.
  uint64_t id;
  struct {
    AudioEdge **edges;
    int32_t n;
    int32_t cap;
  } out_edges;
  int32_t channel_count;
  int32_t channel_mode;
  int32_t interpretation;
  int32_t started;
  bool stopped;
  // A node's kind as the control thread last set it, where the response a
  // program asks for is computed there: a biquad's filter type.
  int32_t control_type;
  // Render thread.
  int32_t r_channel_count;
  int32_t r_channel_mode;
  int32_t r_interpretation;
  AudioEdge **in_heads;
  AudioEdge *out_head;
  AudioBus *in_bus;
  AudioBus *out_bus;
  // Last quantum's outputs, kept for a stale edge to read.
  AudioBus *prev_bus;
  bool keeps_prev;
  int32_t *readers;
  AudioParam **params;
  int32_t nparams;
  AudioSchedule sched;
  bool dropped;
  bool gone;
  bool visiting;
  bool visited;
  // Reached from the destination in this ordering: Chrome renders only what
  // the destination pulls, and a ScriptProcessorNode's events are that.
  bool pulled;
  int32_t order;
  // When the last quantum with sound in its inputs ended, in seconds, and
  // whether the node has since been answered with silence without running:
  // Chrome's `last_non_silent_time_` and the silence it propagates.
  double loud_until;
  bool quiet;
  void *state;
  AudioNotice ended;
  AudioNotice gone_notice;
};

typedef struct {
  // What the node's processor does with a quantum.
  void (*process)(AudioNode *node, AudioEngine *e);
  // Seconds the node may still sound after its input stops, its latency
  // included: Chrome's `TailTime` and `LatencyTime` together. A node without
  // one runs every quantum.
  double (*tail)(AudioNode *node, AudioEngine *e);
  // A message addressed to this node's own state.
  void (*set)(AudioNode *node, AudioEngine *e, AudioMsg *m);
  // The control thread freeing what `state` holds.
  void (*free)(AudioNode *node);
  // The render thread letting the node go, which is where a node whose
  // processor is the program's own lets go of it, on the thread it runs on.
  void (*gone)(AudioNode *node, AudioEngine *e);
} AudioNodeOps;

const AudioNodeOps *tsi_audio_ops(int32_t type);

// `n` frames already written after `taps - 1` frames of history, each
// output its taps summed first to last as Chrome's direct convolution sums
// them; the history then moves up by the block.
void tsi_audio_convolve(float *history, const float *kernel, int32_t taps, int32_t n, float *dst,
                        int32_t stride);

// A convolver's stages over a response, `audio_reverb.c`.
typedef struct AudioReverb AudioReverb;
AudioReverb *tsi_audio_reverb_new(const float *const *channels, int32_t n, int64_t length, float rate,
                                  int32_t slice, bool normalize);
void tsi_audio_reverb_free(AudioReverb *r);
int32_t tsi_audio_reverb_channels(const AudioReverb *r);
int64_t tsi_audio_reverb_length(const AudioReverb *r);
void tsi_audio_reverb_process(AudioReverb *r, const AudioBus *in, AudioBus *out, int32_t n);
AudioNode *tsi_audio_node_of(TsAudioValue *value);
AudioEngine *tsi_audio_engine_of(TsAudioValue *value);

// ---- the engine --------------------------------------------------------------

typedef enum {
  STATE_SUSPENDED = 0,
  STATE_RUNNING,
  STATE_CLOSED,
  STATE_INTERRUPTED,
} AudioState;

typedef struct AudioDeviceOps {
  bool (*open)(AudioEngine *e);
  void (*pause)(AudioEngine *e, bool paused);
  void (*close)(AudioEngine *e);
  double (*latency)(AudioEngine *e);
} AudioDeviceOps;

struct AudioEngine {
  float rate;
  int32_t quantum;
  int32_t channels;
  bool offline;
  // An offline context's frames in all, or 0 where the program named none
  // and it renders for as long as it is asked to.
  int64_t length;
  // The rendering thread's clock, which the control thread reads for
  // `currentTime`.
  _Atomic int64_t frame;
  _Atomic int32_t state;
  // Control thread.
  int32_t control_state;
  uint64_t next_id;
  AudioQueue queue;
  TsQueue *home;
  TsWork bell;
  _Atomic bool rung;
  void *closure;
  bool held;
  const AudioDeviceOps *device;
  void *device_state;
  AudioNode *destination;
  AudioNode *listener_control;
  int32_t nnodes_control;
  int32_t node_cap_control;
  int32_t pool_wanted;
  int32_t pool_given;
  int32_t pending;
  AudioWave *basic[4];
  // Render → control.
  _Atomic(AudioNotice *) notices;
  // Render thread.
  AudioNode **nodes;
  int32_t nnodes;
  int32_t node_cap;
  AudioNode **order;
  int32_t norder;
  bool dirty;
  bool pulling;
  float **pool;
  int32_t npool;
  int32_t pool_cap;
  int32_t pool_total;
  float *zeros;
  bool r_running;
  AudioNode *listener;
  // An offline context's buffers still to render, oldest first, and the
  // suspensions the program scheduled in it, earliest first. `chunks`,
  // `resumed`, `closing` and `offline_done` are under `wait_lock`.
  struct AudioChunk *chunks;
  AudioRequest *suspends;
  pthread_t thread;
  bool thread_started;
  pthread_mutex_t wait_lock;
  pthread_cond_t wait_cond;
  bool resumed;
  // `close()`'s answer, which the offline thread gives once it has stopped.
  AudioRequest *closing;
  bool offline_done;
  _Atomic bool offline_stop;
  // Render thread: every frame the finished buffers hold.
  int64_t rendered_frames;
  // Control thread: buffers asked for and not yet heard back about.
  int32_t owed;
  // The null sink's thread, for a context with no device to play to.
  _Atomic bool sink_stop;
  // Decodes finished and not yet handed to TypeScript.
  struct DecodeJob *decoded;
  // The worklet, once a module has been added, whose thread renders from
  // then on. Read by the device's thread, so atomic.
  _Atomic(AudioWorklet *) worklet;
};

void tsi_audio_notice(AudioEngine *e, AudioNotice *n);
// `decodeAudioData`'s decoder and Chrome's resampler, `audio_decode.c`, which
// the HRTF database is read through as Chrome reads it.
AudioData *tsi_audio_decode_memory(const uint8_t *b, size_t n, float rate, int32_t *unbuilt);
void tsi_audio_resample(const float *source, int64_t frames, double ratio, float *out, int64_t out_frames);
// `PannerNode`'s HRTF model, `audio_hrtf.c`.
typedef struct AudioHrtf AudioHrtf;
AudioHrtf *tsi_audio_hrtf_new(float rate, int32_t quantum);
void tsi_audio_hrtf_free(AudioHrtf *h);
double tsi_audio_hrtf_latency(const AudioHrtf *h, float rate);
bool tsi_audio_hrtf_pan(AudioHrtf *h, bool offline, float rate, double azimuth, double elevation,
                        const float *src_l, const float *src_r, float *dst_l, float *dst_r, int32_t frames);
// A decode `audio_decode.c` finished for this context, told to TypeScript.
// `outcome` is -1 for decoded, else why not: 0 for bytes nothing decodes and
// a positive number for a format a page decodes that this does not yet.
void tsi_audio_decoded(AudioEngine *e, double id, int32_t outcome);
// `fn(arg)` where this context renders: on its worklet's thread where it has
// one, waited for, and here where it does not. Every render goes through it,
// so a processor runs where its module's bindings are.
void tsi_audio_on_render_thread(AudioEngine *e, void (*fn)(void *), void *arg);
// Set by the first `addModule`, so a context with no worklet links none of
// `audio_worklet.c`.
extern void (*tsi_audio_worklet_call)(AudioWorklet *w, void (*fn)(void *), void *arg);
extern void (*tsi_audio_worklet_stop)(AudioEngine *e);
bool tsi_audio_worklet_here(const AudioWorklet *w);
// Set by the first `AudioWorkletNode`, which is the only way one can exist.
extern const AudioNodeOps *tsi_audio_worklet_ops;
// A node whose ports and parameters its caller says, which is an
// `AudioWorkletNode`'s: four numbers a parameter, its default, its minimum,
// its maximum, and 1 for k-rate.
TsAudioValue *tsi_audio_node_custom(TsAudioValue *context, int32_t type, int32_t inputs,
                                    int32_t outputs, int32_t nparams, const double *params,
                                    void *state);
// Set by the first decode, so an engine that never decodes links no decoder:
// what frees the answers a context closed before taking.
extern void (*tsi_audio_decode_free)(AudioEngine *e);
void tsi_audio_send(AudioEngine *e, AudioMsg *m);
AudioMsg *tsi_audio_msg(AudioEngine *e, int32_t op);
// Renders one quantum into `out`, interleaved or planar, and answers whether
// the graph ran.
bool tsi_audio_render(AudioEngine *e, float *const *out, int32_t channels);
float *tsi_audio_buffer(AudioEngine *e);
void tsi_audio_retain_buffer(float *data);
void tsi_audio_release_buffer(AudioEngine *e, float *data);
void tsi_audio_bus_release(AudioEngine *e, AudioBus *bus);
bool tsi_audio_bus_alloc(AudioEngine *e, AudioBus *bus, int32_t channels);
void tsi_audio_bus_zero_from(AudioBus *bus, int32_t frame, int32_t frames);
void tsi_audio_mix(AudioEngine *e, AudioBus *into, const AudioBus *from, int32_t interpretation);
void tsi_audio_finish(AudioNode *node, AudioEngine *e);
// The bus an edge reads this quantum, and that it has read it.
const AudioBus *tsi_audio_source(const AudioEdge *edge);
void tsi_audio_consumed(AudioEngine *e, AudioEdge *edge);
double tsi_audio_now(AudioEngine *e);

// The scheduled-source arithmetic every source shares: where in this quantum
// the source plays and by how much its true start falls between frames.
typedef struct {
  int32_t offset;
  int32_t frames;
  double start_offset;
} AudioSpan;

AudioSpan tsi_audio_schedule(AudioNode *node, AudioEngine *e);
size_t tsi_audio_time_frame(double time, double rate, int32_t rounding);

[[noreturn]] void tsi_audio_throw(const char *name, const char *message);

// Numerically the functions V8 and Chrome's Web Audio compute, which is what
// makes an automation curve agree with the page's to the last bit.
double ts_math_exp(double x);
double ts_math_log2(double x);
double ts_math_sin(double x);
double ts_math_asin(double x);
double ts_math_log10(double x);
double ts_math_cos(double x);
double ts_math_log(double x);
double ts_math_atan2(double y, double x);
double tsi_fdlibm_pow(double x, double y);

#endif
