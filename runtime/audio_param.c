// `AudioParam`: the automation timeline and the value a node reads from it.
//
// This is Chrome's timeline (`audio_param_handler.cc`) in C, event for event
// and rounding for rounding, because the page is what a program here is held
// to and the standard leaves the edges to the implementation: where a ramp
// starts when it follows a `setTargetAtTime`, which frame a time between two
// frames lands on, when a target has converged. Its transcendental functions
// are fdlibm's, as Chrome's are, so an automation curve agrees to the bit.
//
// The control thread inserts and cancels under the lock; the render thread
// reads under a try and, finding the lock held, keeps last quantum's value,
// which is Chrome's answer to the same race. The render thread never frees:
// events that have passed are skipped by index and the control thread prunes
// them the next time it holds the lock.

#include "audio.h"

#include "except.h"

#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

// Chrome's x86 build computes the ramps four frames at a time in SSE float
// arithmetic, one multiply and one add per step, and a fused multiply-add
// would round differently from it.
#pragma STDC FP_CONTRACT OFF

// For a SetTarget event, the number of time constants after which the event
// has converged, and the relative distance from the target that counts as
// converged before then: exp(-10).
static const float kTimeConstantsToConverge = 10.0f;
static const float kSetTargetThreshold = 4.539992976248485e-05f;

static bool try_lock(AudioParam *p) { return !atomic_flag_test_and_set_explicit(&p->lock, memory_order_acquire); }

static void free_dead(AudioParam *p);

// The control thread's lock, which is also where it frees what the render
// thread parked.
static void lock(AudioParam *p) {
  while (atomic_flag_test_and_set_explicit(&p->lock, memory_order_acquire)) {
  }
  free_dead(p);
}

static void unlock(AudioParam *p) { atomic_flag_clear_explicit(&p->lock, memory_order_release); }

void tsi_audio_param_init(AudioParam *p, AudioNode *node, AudioEngine *engine, float def,
                          float min, float max, bool a_rate, bool fixed_rate) {
  memset(p, 0, sizeof *p);
  p->node = node;
  p->engine = engine;
  atomic_flag_clear(&p->lock);
  atomic_init(&p->intrinsic, def);
  p->default_value = def;
  p->min = min;
  p->max = max;
  p->a_rate = a_rate;
  p->fixed_rate = fixed_rate;
  p->values = aligned_alloc(64, (size_t)engine->quantum * sizeof(float) + 64);
  p->constant = true;
  p->last = def;
}

static void free_event(AudioEvent *ev) {
  free(ev->curve);
  ev->curve = NULL;
}

void tsi_audio_param_free(AudioParam *p) {
  free_dead(p);
  for (int32_t i = 0; i < p->nevents; i++) free_event(&p->events[i]);
  free(p->events);
  free(p->values);
}

static float clamp_float(float v, float lo, float hi) { return v < lo ? lo : v > hi ? hi : v; }

// ---- the event list ---------------------------------------------------------------

static double current_time(AudioEngine *e) {
  return (double)atomic_load_explicit(&e->frame, memory_order_relaxed) / (double)e->rate;
}

static void reserve(AudioParam *p, int32_t more) {
  if (p->nevents + more <= p->cap) return;
  int32_t cap = p->cap ? p->cap * 2 : 8;
  while (cap < p->nevents + more) cap *= 2;
  AudioEvent *events = realloc(p->events, (size_t)cap * sizeof *events);
  if (!events) tsi_audio_throw("NotSupportedError", "not enough memory for the automation");
  p->events = events;
  p->cap = cap;
}

// The curves the render thread dropped from the timeline, which the control
// thread frees the next time it holds the lock.
static void free_dead(AudioParam *p) {
  for (int32_t i = 0; i < p->ndead; i++) free(p->dead[i]);
  p->ndead = 0;
}

// Chrome keeps at least one event, so a timeline whose events have all passed
// still answers the last one's value. On the render thread a curve cannot be
// freed, so it is parked; with nowhere to park it the event simply stays,
// which costs time and changes no value.
static void remove_old(AudioParam *p, int32_t count, bool render) {
  if (p->nevents <= 1) return;
  int32_t n = count < p->nevents - 1 ? count : p->nevents - 1;
  for (int32_t i = 0; i < n; i++) {
    AudioEvent *ev = &p->events[i];
    if (!ev->curve) continue;
    if (!render) {
      free_event(ev);
    } else if (p->ndead < AUDIO_DEAD_CURVES) {
      p->dead[p->ndead++] = ev->curve;
      ev->curve = NULL;
    } else {
      n = i;
      break;
    }
  }
  if (n <= 0) return;
  memmove(p->events, p->events + n, (size_t)(p->nevents - n) * sizeof *p->events);
  p->nevents -= n;
}

static void remove_from(AudioParam *p, int32_t first) {
  for (int32_t i = first; i < p->nevents; i++) free_event(&p->events[i]);
  p->nevents = first;
}

static bool is_event_current(const AudioEvent *ev, const AudioEvent *next, size_t frame,
                             double rate) {
  if (!next) return true;
  if (next->time * rate >= (double)frame) return true;
  const double event_frame = ev->time * rate;
  return (ev->type == EVENT_SET_VALUE || ev->type == EVENT_CURVE_END) &&
         event_frame <= (double)frame && (double)frame < event_frame + 1;
}

static const char *event_name(int32_t type) {
  switch (type) {
    case EVENT_SET_VALUE: return "setValueAtTime";
    case EVENT_LINEAR: return "linearRampToValueAtTime";
    case EVENT_EXPONENTIAL: return "exponentialRampToValue";
    case EVENT_SET_TARGET: return "setTargetAtTime";
    case EVENT_CURVE: return "setValueCurveAtTime";
    default: return "automation";
  }
}

[[noreturn]] static void overlap(AudioParam *p, const AudioEvent *ev, const AudioEvent *with) {
  char message[160];
  snprintf(message, sizeof message, "%s(%.16g) overlaps %s(%.16g)", event_name(ev->type),
           ev->time, event_name(with->type), with->time);
  unlock(p);
  free(ev->curve);
  tsi_audio_throw("NotSupportedError", message);
}

// Inserted after every event at the same time and before any later one; a
// curve may not overlap another event and no event may start inside a curve.
static void insert_event(AudioParam *p, AudioEvent ev) {
  AudioEngine *e = p->engine;
  const double insert_time = ev.time;
  ev.fresh = true;
  if (p->nevents > 0) {
    const size_t frame = (size_t)atomic_load_explicit(&e->frame, memory_order_relaxed);
    int32_t skipped = 0;
    for (int32_t i = 0; i < p->nevents; i++) {
      const AudioEvent *next = i < p->nevents - 1 ? &p->events[i + 1] : NULL;
      if (is_event_current(&p->events[i], next, frame, (double)e->rate)) break;
      skipped++;
    }
    if (skipped > 0) remove_old(p, skipped, false);
  }
  if (p->nevents == 0 && (ev.type == EVENT_LINEAR || ev.type == EVENT_EXPONENTIAL)) {
    reserve(p, 1);
    p->events[0] = (AudioEvent){
      .type = EVENT_SET_VALUE, .value = ev.initial, .time = current_time(e), .fresh = true};
    p->nevents = 1;
  }
  if (p->nevents == 0) {
    reserve(p, 1);
    p->events[0] = ev;
    p->nevents = 1;
    return;
  }
  int32_t at = p->nevents;
  int32_t ub = at - 1;
  if (p->events[p->nevents - 1].time > insert_time) {
    int32_t lo = 0, hi = p->nevents;
    while (lo < hi) {
      int32_t mid = (lo + hi) / 2;
      if (insert_time < p->events[mid].time) hi = mid;
      else lo = mid + 1;
    }
    at = lo;
    ub = at;
  }
  if (ev.type == EVENT_CURVE) {
    const double end = ev.time + ev.duration;
    for (int32_t i = ub; i >= 0; i--) {
      const AudioEvent *test = &p->events[i];
      if (test->type == EVENT_CURVE_END || test->type == EVENT_CANCEL) continue;
      if (test->type == EVENT_CURVE) {
        const double test_end = test->time + test->duration;
        if (ev.time < test_end && test->time < end) overlap(p, &ev, test);
      } else if (test->time > ev.time && test->time < end) {
        overlap(p, &ev, test);
      }
      if (test->time < insert_time) break;
    }
  } else {
    for (int32_t i = ub; i >= 0; i--) {
      const AudioEvent *test = &p->events[i];
      if (test->type == EVENT_CURVE_END || test->type == EVENT_CANCEL) continue;
      if (test->type == EVENT_CURVE) {
        const double end = test->time + test->duration;
        if (ev.type != EVENT_CURVE_END && ev.time >= test->time && ev.time < end)
          overlap(p, &ev, test);
      }
      if (test->time < insert_time) break;
    }
  }
  reserve(p, 1);
  memmove(p->events + at + 1, p->events + at, (size_t)(p->nevents - at) * sizeof *p->events);
  p->events[at] = ev;
  p->nevents++;
}

// ---- what a program calls ----------------------------------------------------------

static AudioParam *param_of(TsAudioValue *value) {
  if (!value || (void *)value == tsi_null || value->type != AUDIO_PARAM)
    tsi_throw_named("TypeError", "not an AudioParam");
  return value->u.param;
}

static void require_time(double time, const char *what) {
  if (time >= 0 && isfinite(time)) return;
  char message[96];
  snprintf(message, sizeof message, "%s must be a finite non-negative number: %.17g", what, time);
  tsi_throw_named("RangeError", message);
}

static void require_value(double value) {
  if (!isfinite(value)) tsi_throw_named("TypeError", "The provided float value is non-finite.");
}

static double clamped_to_now(AudioParam *p, double time) {
  double now = current_time(p->engine);
  return time > now ? time : now;
}

double ts_audio_param_value(TsAudioValue *value) {
  return (double)atomic_load_explicit(&param_of(value)->intrinsic, memory_order_relaxed);
}

double ts_audio_param_default(TsAudioValue *value) { return (double)param_of(value)->default_value; }
double ts_audio_param_min(TsAudioValue *value) { return (double)param_of(value)->min; }
double ts_audio_param_max(TsAudioValue *value) { return (double)param_of(value)->max; }

void ts_audio_param_set_value_at(TsAudioValue *value, double v, double time) {
  AudioParam *p = param_of(value);
  require_value(v);
  require_time(time, "Time");
  time = clamped_to_now(p, time);
  lock(p);
  insert_event(p, (AudioEvent){.type = EVENT_SET_VALUE, .value = (float)v, .time = time});
  unlock(p);
}

// `value`'s setter: the intrinsic value first, so reading it straight back
// answers what was written, clamped; then the automation event at now.
void ts_audio_param_set_value(TsAudioValue *value, double v) {
  AudioParam *p = param_of(value);
  require_value(v);
  float clamped = clamp_float((float)v, p->min, p->max);
  atomic_store_explicit(&p->intrinsic, clamped, memory_order_relaxed);
  ts_audio_param_set_value_at(value, (double)clamped, current_time(p->engine));
}

void ts_audio_param_ramp(TsAudioValue *value, double v, double time, int32_t exponential) {
  AudioParam *p = param_of(value);
  require_value(v);
  require_time(time, "Time");
  if (exponential != 0 && (float)v == 0.0f) {
    char message[160];
    snprintf(message, sizeof message,
             "The float target value provided (%.9g) should not be in the range (%.9g, %.9g).", v,
             -1.40129846e-45, 1.40129846e-45);
    tsi_throw_named("RangeError", message);
  }
  float initial = atomic_load_explicit(&p->intrinsic, memory_order_relaxed);
  double call_time = current_time(p->engine);
  time = clamped_to_now(p, time);
  lock(p);
  insert_event(p, (AudioEvent){
                      .type = exponential != 0 ? EVENT_EXPONENTIAL : EVENT_LINEAR,
                      .value = (float)v, .time = time, .initial = initial, .call_time = call_time});
  unlock(p);
}

void ts_audio_param_target(TsAudioValue *value, double target, double time, double constant) {
  AudioParam *p = param_of(value);
  require_value(target);
  require_time(time, "Time");
  if (!(constant >= 0 && isfinite(constant))) {
    require_value(constant);
    require_time(constant, "Time constant");
  }
  time = clamped_to_now(p, time);
  lock(p);
  if ((float)constant == 0.0f)
    insert_event(p, (AudioEvent){.type = EVENT_SET_VALUE, .value = (float)target, .time = time});
  else
    insert_event(p, (AudioEvent){.type = EVENT_SET_TARGET, .value = (float)target, .time = time,
                                 .constant = (double)(float)constant});
  unlock(p);
}

void ts_audio_param_curve(TsAudioValue *value, TsArray *values, double time, double duration) {
  AudioParam *p = param_of(value);
  require_time(time, "Time");
  if (!(duration > 0 && isfinite(duration))) {
    char message[96];
    snprintf(message, sizeof message, "Duration must be a finite positive number: %.17g", duration);
    tsi_throw_named("RangeError", message);
  }
  tsi_view_validate(values);
  const int64_t n = values->len;
  if (n < 2) {
    char message[96];
    snprintf(message, sizeof message,
             "The curve length provided (%lld) is less than the minimum bound (2).", (long long)n);
    tsi_audio_throw("InvalidStateError", message);
  }
  const float *source = (const float *)(const void *)values->data;
  for (int64_t i = 0; i < n; i++)
    if (!isfinite(source[i])) tsi_throw_named("TypeError", "The provided float value is non-finite.");
  float *curve = malloc((size_t)n * sizeof(float));
  if (!curve) tsi_audio_throw("NotSupportedError", "not enough memory for the curve");
  memcpy(curve, source, (size_t)n * sizeof(float));
  time = clamped_to_now(p, time);
  lock(p);
  insert_event(p, (AudioEvent){.type = EVENT_CURVE, .time = time, .duration = duration,
                               .curve = curve, .curve_len = (int32_t)n,
                               .curve_rate = (double)(n - 1) / duration,
                               .curve_end = curve[n - 1]});
  insert_event(p, (AudioEvent){.type = EVENT_CURVE_END, .value = curve[n - 1],
                               .time = time + duration});
  unlock(p);
}

static float linear_at(double t, float v1, double t1, float v2, double t2) {
  return (float)((double)v1 + (double)(v2 - v1) * (t - t1) / (t2 - t1));
}

static float exponential_at(double t, float v1, double t1, float v2, double t2) {
  if (v1 == 0.0f || signbit(v1) != signbit(v2)) return v1;
  return (float)((double)v1 * tsi_fdlibm_pow((double)(v2 / v1), (t - t1) / (t2 - t1)));
}

static float curve_at(double t, double t1, double duration, const float *curve, int32_t n) {
  double index = (double)(n - 1) / duration * (t - t1);
  size_t k = (size_t)index;
  if (k > (size_t)(n - 1)) k = (size_t)(n - 1);
  size_t k1 = k + 1 < (size_t)(n - 1) ? k + 1 : (size_t)(n - 1);
  double delta = index - (double)k;
  if (delta > 1) delta = 1;
  return (float)((double)curve[k] + (double)(curve[k1] - curve[k]) * delta);
}

void ts_audio_param_cancel(TsAudioValue *value, double time) {
  AudioParam *p = param_of(value);
  require_time(time, "Time");
  time = clamped_to_now(p, time);
  lock(p);
  for (int32_t i = 0; i < p->nevents; i++) {
    const AudioEvent *ev = &p->events[i];
    if (ev->time >= time ||
        (ev->type == EVENT_CURVE && ev->time <= time && ev->time + ev->duration > time)) {
      remove_from(p, i);
      break;
    }
  }
  unlock(p);
}

void ts_audio_param_hold(TsAudioValue *value, double time) {
  AudioParam *p = param_of(value);
  require_time(time, "Time");
  time = clamped_to_now(p, time);
  lock(p);
  int32_t i;
  for (i = 0; i < p->nevents; i++)
    if (p->events[i].time > time) break;
  int32_t cancelled = i;
  if (i > 0 && (p->events[i - 1].type == EVENT_SET_TARGET || p->events[i - 1].type == EVENT_CURVE)) {
    cancelled = i - 1;
  } else if (i >= p->nevents) {
    unlock(p);
    return;
  }
  AudioEvent ev = p->events[cancelled];
  AudioEvent insert = {.type = EVENT_NONE};
  AudioEvent insert_value = {.type = EVENT_NONE};
  switch (ev.type) {
    case EVENT_LINEAR:
    case EVENT_EXPONENTIAL:
      insert = (AudioEvent){.type = EVENT_CANCEL, .time = time, .saved_type = ev.type,
                            .saved_value = ev.value, .saved_time = ev.time};
      break;
    case EVENT_SET_TARGET:
      if (ev.time < time) {
        cancelled++;
        insert = (AudioEvent){.type = EVENT_CANCEL, .time = time, .saved_type = EVENT_NONE};
      }
      break;
    case EVENT_CURVE:
      if (ev.time < time) {
        if (time > ev.time + ev.duration) {
          cancelled++;
        } else {
          double duration = time - ev.time;
          float end = curve_at(time, ev.time, ev.duration, ev.curve, ev.curve_len);
          float *curve = malloc((size_t)ev.curve_len * sizeof(float));
          if (curve) memcpy(curve, ev.curve, (size_t)ev.curve_len * sizeof(float));
          insert = ev;
          insert.curve = curve;
          insert.duration = duration;
          insert.curve_end = end;
          insert_value = (AudioEvent){.type = EVENT_SET_VALUE, .value = end, .time = ev.time + duration};
        }
      }
      break;
    default: break;
  }
  if (cancelled < p->nevents) remove_from(p, cancelled);
  if (insert.type != EVENT_NONE) {
    insert_event(p, insert);
    if (insert_value.type != EVENT_NONE) insert_event(p, insert_value);
  }
  unlock(p);
}

double ts_audio_param_rate(TsAudioValue *value) { return param_of(value)->a_rate ? 0 : 1; }

// A rate the node fixes refuses a change; the render thread reads the flag
// between quanta, so a byte store is all a change is.
void ts_audio_param_set_rate(TsAudioValue *value, double k_rate) {
  AudioParam *p = param_of(value);
  bool a_rate = k_rate == 0;
  if (a_rate == p->a_rate) return;
  if (p->fixed_rate) tsi_audio_throw("InvalidStateError", "this AudioParam's automationRate is fixed");
  atomic_thread_fence(memory_order_release);
  p->a_rate = a_rate;
}

// ---- the render thread's half ----------------------------------------------------

static bool has_set_target_converged(float value, float target, double now, double start,
                                     double constant) {
  if (now > start + (double)kTimeConstantsToConverge * constant) return true;
  if (target == 0 && fabsf(value) < kSetTargetThreshold) return true;
  if (target != 0 && fabsf(target - value) < kSetTargetThreshold * fabsf(value)) return true;
  return false;
}

static double discrete_time_constant(double constant, double rate) {
  return 1 - ts_math_exp(-1 / (rate * constant));
}

static void fill(float *values, size_t from, size_t to, float v) {
  for (size_t i = from; i < to; i++) values[i] = v;
}

// The events the control thread inserted since the render thread last looked
// may be timed before now, because the control thread's clock trails this
// one; they take effect now, which Chrome does by clamping here.
static void clamp_fresh(AudioParam *p, double now) {
  bool clamped = false;
  for (int32_t i = 0; i < p->nevents; i++) {
    AudioEvent *ev = &p->events[i];
    if (!ev->fresh) continue;
    ev->fresh = false;
    if (ev->type == EVENT_CURVE || ev->type == EVENT_CURVE_END) continue;
    if (ev->time < now) {
      ev->time = now;
      clamped = true;
    }
  }
  if (!clamped) return;
  for (int32_t i = 1; i < p->nevents; i++) {
    AudioEvent ev = p->events[i];
    int32_t j = i - 1;
    while (j >= 0 && p->events[j].time > ev.time) {
      p->events[j + 1] = p->events[j];
      j--;
    }
    p->events[j + 1] = ev;
  }
}

typedef struct {
  size_t frame;
  float value;
  size_t write;
} Step;

// Chrome's x86 `ProcessLinearRamp`: four frames at a time, each group the
// last plus a float step, then the remainder frame by frame.
static Step linear_ramp(size_t fill_to, double t1, double t2, float v1, float v2, double rate,
                        float *values, Step s) {
  double delta_time = t2 - t1;
  float k = delta_time <= 1.17549435e-38 ? 0 : (float)(1 / delta_time);
  const float value_delta = v2 - v1;
  if (fill_to > s.write) {
    const float step = (float)(1 / rate);
    const float offset = (float)((double)s.frame / rate - t1);
    const float scale = k * value_delta;
    float lane[4];
    for (int j = 0; j < 4; j++) lane[j] = (step * (float)j + offset) * scale + v1;
    const float inc = (float)(4 / rate * (double)k * (double)value_delta);
    const size_t trunc = s.write + ((fill_to - s.write) / 4) * 4;
    s.frame += trunc - s.write;
    for (; s.write < trunc; s.write += 4) {
      for (int j = 0; j < 4; j++) {
        values[s.write + (size_t)j] = lane[j];
        lane[j] += inc;
      }
    }
  }
  if (s.write >= 1) s.value = values[s.write - 1];
  for (; s.write < fill_to; s.write++) {
    float x = (float)(((double)s.frame / rate - t1) * (double)k);
    s.value = v1 + x * value_delta;
    values[s.write] = s.value;
    s.frame++;
  }
  return s;
}

static Step exponential_ramp(size_t fill_to, double t1, double t2, float v1, float v2, double rate,
                             float *values, Step s) {
  if (v1 * v2 <= 0 || t1 >= t2) {
    s.value = v1;
    fill(values, s.write, fill_to, s.value);
    s.write = fill_to;
    return s;
  }
  double delta_time = t2 - t1;
  double frames = delta_time * rate;
  double multiplier = tsi_fdlibm_pow((double)(v2 / v1), 1.0 / frames);
  s.value = (float)((double)v1 * tsi_fdlibm_pow((double)v2 / (double)v1,
                                                ((double)s.frame / rate - t1) / delta_time));
  double accumulator = (double)s.value;
  for (; s.write < fill_to; s.write++) {
    s.value = (float)accumulator;
    values[s.write] = s.value;
    accumulator *= multiplier;
    s.frame++;
  }
  if ((double)s.frame > t2 * rate - 0.5) s.value = v2;
  return s;
}

static Step set_target(size_t fill_to, double t1, float target, double rate, double control_rate,
                       size_t fill_to_end, const AudioEvent *ev, float *values, Step s) {
  float constant = (float)ev->constant;
  float discrete = (float)discrete_time_constant((double)constant, control_rate);
  double ramp_start = t1 * rate;
  if (ramp_start <= (double)s.frame && (double)s.frame < ramp_start + 1)
    s.value = (float)((double)target + (double)(s.value - target) *
                                           ts_math_exp(-((double)s.frame / rate - t1) / (double)constant));
  else
    s.value += (target - s.value) * discrete;
  if (has_set_target_converged(s.value, target, (double)s.frame / rate, t1, (double)constant)) {
    s.frame += fill_to - s.write;
    fill(values, s.write, fill_to, target);
    s.write = fill_to;
    return s;
  }
  // Chrome's x86 unrolling: four frames from one value, with the recursion
  // v' = v + (t - v)c solved four steps ahead.
  if (fill_to > s.write) {
    const float c0 = discrete;
    const float c1 = c0 * (2 - c0);
    const float c2 = c0 * ((c0 - 3) * c0 + 3);
    const float c3 = c0 * (c0 * ((4 - c0) * c0 - 6) + 4);
    const float c[4] = {0, c0, c1, c2};
    const size_t trunc = s.write + ((fill_to - s.write) / 4) * 4;
    for (; s.write < trunc; s.write += 4) {
      const float delta = target - s.value;
      for (int j = 0; j < 4; j++) values[s.write + (size_t)j] = s.value + delta * c[j];
      s.value += delta * c3;
    }
  }
  for (; s.write < fill_to; s.write++) {
    values[s.write] = s.value;
    s.value += (target - s.value) * discrete;
  }
  if (s.write >= 1) s.value = values[s.write - 1];
  s.frame = fill_to_end;
  return s;
}

static Step value_curve(size_t fill_to, double t1, double rate, size_t start_frame, size_t end_frame,
                        size_t fill_to_end, const AudioEvent *ev, float *values, Step s) {
  const float *curve = ev->curve;
  const int32_t n = ev->curve_len;
  double duration = ev->duration;
  double per_frame = ev->curve_rate / rate;
  if (!curve || n <= 0 || duration <= 0 || rate <= 0) {
    s.frame = fill_to_end;
    fill(values, s.write, fill_to, s.value);
    s.write = fill_to;
    return s;
  }
  size_t next_fill_to = fill_to;
  double curve_end_frame = ceil(rate * (t1 + duration));
  fill_to_end = (double)end_frame > curve_end_frame ? (size_t)curve_end_frame : end_frame;
  fill_to = fill_to_end < start_frame ? 0 : fill_to_end - start_frame;
  if (fill_to > next_fill_to) fill_to = next_fill_to;
  double virtual_index = 0;
  if (t1 < (double)s.frame / rate) virtual_index = per_frame * ((double)s.frame - t1 * rate);
  s.value = ev->curve_end;
  size_t k = 0;
  // Chrome's x86 path: four frames at a time with the index in float, then
  // the remainder in double from where the groups stopped.
  if (fill_to > s.write) {
    const float base = (float)virtual_index;
    const float per = (float)per_frame;
    const float last = (float)(n - 1);
    float lane_k[4] = {0, 1, 2, 3};
    const size_t steps = ((fill_to - s.write) / 4) * 4;
    const size_t trunc = s.write + steps;
    for (; s.write < trunc; s.write += 4) {
      for (int j = 0; j < 4; j++) {
        const float index = base + lane_k[j] * per;
        const int32_t i0 = (int32_t)(index < last ? index : last);
        const float next = index + 1;
        const int32_t i1 = (int32_t)(next < last ? next : last);
        float delta = index - (float)i0;
        if (delta > 1) delta = 1;
        const float c0 = curve[i0];
        const float c1 = curve[i1];
        values[s.write + (size_t)j] = c0 + (c1 - c0) * delta;
        lane_k[j] += 4;
      }
    }
    k = steps;
  }
  if (s.write >= 1) s.value = values[s.write - 1];
  for (; s.write < fill_to; s.write++) {
    double index = virtual_index + (double)k * per_frame;
    size_t i0 = index < (double)n ? (size_t)index : (size_t)(n - 1);
    size_t i1 = i0 + 1 < (size_t)(n - 1) ? i0 + 1 : (size_t)(n - 1);
    double delta = index - (double)i0;
    if (delta > 1) delta = 1;
    k++;
    s.value = (float)((double)curve[i0] + (double)(curve[i1] - curve[i0]) * delta);
    values[s.write] = s.value;
  }
  if (s.write < next_fill_to) {
    s.value = ev->curve_end;
    fill(values, s.write, next_fill_to, s.value);
    s.write = next_fill_to;
  }
  s.frame += next_fill_to;
  return s;
}

static Step cancel_values(size_t fill_to, double t1, double rate, double control_rate,
                          size_t fill_to_end, const AudioEvent *ev, const AudioParam *p, int32_t index,
                          float *values, Step s) {
  if (ev->has_cancelled_value) {
    s.value = ev->value;
  } else {
    double cancel_frame = t1 * rate;
    if (index >= 1 && cancel_frame <= (double)s.frame && (double)s.frame < cancel_frame + 1) {
      const AudioEvent *last = &p->events[index - 1];
      if (last->type == EVENT_SET_TARGET) {
        float discrete = (float)discrete_time_constant((double)(float)last->constant, control_rate);
        s.value += (last->value - s.value) * discrete;
      }
    }
  }
  fill(values, s.write, fill_to, s.value);
  s.write = fill_to;
  s.frame = fill_to_end;
  return s;
}

// The values for frames [start, end), written to `values`, and the last one,
// which becomes `[[current value]]`. Only ever under the lock.
static float values_for_range(AudioParam *p, size_t start, size_t end, float def, float *values,
                              size_t count, double rate, double control_rate, int32_t quantum) {
  if (p->nevents == 0 || (double)end / rate <= p->events[0].time) {
    fill(values, 0, count, def);
    return def;
  }
  clamp_fresh(p, (double)start / rate);
  // Every event in the past and finished: the value is constant from here.
  {
    const AudioEvent *last = &p->events[p->nevents - 1];
    const double now = (double)start / rate;
    if (last->time + 1.5 * quantum / rate < now) {
      bool done = true;
      if (last->type == EVENT_SET_TARGET) {
        if (has_set_target_converged(def, last->value, now, last->time, last->constant))
          def = last->value;
        else
          done = false;
      }
      if (done) {
        fill(values, 0, count, def);
        remove_old(p, p->nevents, true);
        return def;
      }
    }
  }
  Step s = {.frame = start, .value = def, .write = 0};
  {
    double first = p->events[0].time;
    if (first > (double)start / rate) {
      size_t fill_to_end = end;
      double first_frame = ceil(first * rate);
      if ((double)end > first_frame) fill_to_end = (size_t)first_frame;
      size_t fill_to = fill_to_end - start;
      if (fill_to > count) fill_to = count;
      fill(values, 0, fill_to, def);
      s.write = fill_to;
      s.frame += fill_to;
    }
  }
  s.value = def;
  int32_t skipped = 0;
  for (int32_t i = 0; i < p->nevents && s.write < count; i++) {
    AudioEvent *ev = &p->events[i];
    AudioEvent *next = i < p->nevents - 1 ? &p->events[i + 1] : NULL;
    if (!is_event_current(ev, next, s.frame, rate)) {
      skipped++;
      continue;
    }
    int32_t next_type = next ? next->type : EVENT_NONE;
    // A ramp after a target starts where the target has got to: the target
    // is rewritten as that value at this frame.
    if (ev->type == EVENT_SET_TARGET && (next_type == EVENT_LINEAR || next_type == EVENT_EXPONENTIAL)) {
      if (fabs(2 * rate * ev->time - 2 * (double)s.frame + 1) <= 1) {
        s.value = (float)((double)ev->value + (double)(s.value - ev->value) *
                                                  ts_math_exp(-((double)s.frame / rate - ev->time) /
                                                              ev->constant));
      } else {
        float discrete = (float)discrete_time_constant(ev->constant, control_rate);
        s.value += (ev->value - s.value) * discrete;
      }
      *ev = (AudioEvent){.type = EVENT_SET_VALUE, .value = s.value, .time = (double)s.frame / rate};
    }
    const float v1 = ev->value;
    const double t1 = ev->time;
    float v2 = next ? next->value : v1;
    double t2 = next ? next->time : (double)end / rate + 1;
    if (next && next->type == EVENT_CANCEL && next->saved_type != EVENT_NONE) {
      switch (ev->type) {
        case EVENT_CANCEL:
        case EVENT_LINEAR:
        case EVENT_EXPONENTIAL:
        case EVENT_CURVE_END:
        case EVENT_SET_VALUE:
          t2 = next->time;
          next_type = next->saved_type;
          if (next->has_cancelled_value) {
            v2 = next->value;
          } else {
            if (next->saved_type == EVENT_LINEAR)
              v2 = linear_at(next->time, v1, t1, next->saved_value, next->saved_time);
            else
              v2 = exponential_at(next->time, v1, t1, next->saved_value, next->saved_time);
            next->value = v2;
            next->has_cancelled_value = true;
          }
          break;
        default: break;
      }
    }
    const size_t fill_to_end = (double)end > t2 * rate ? (size_t)ceil(t2 * rate) : end;
    size_t fill_to = fill_to_end - start;
    if (fill_to > count) fill_to = count;
    if (next_type == EVENT_LINEAR) {
      s = linear_ramp(fill_to, t1, t2, v1, v2, rate, values, s);
    } else if (next_type == EVENT_EXPONENTIAL) {
      s = exponential_ramp(fill_to, t1, t2, v1, v2, rate, values, s);
    } else {
      switch (ev->type) {
        case EVENT_SET_VALUE:
        case EVENT_CURVE_END:
        case EVENT_LINEAR:
        case EVENT_EXPONENTIAL:
          s.frame = fill_to_end;
          s.value = ev->value;
          fill(values, s.write, fill_to, s.value);
          s.write = fill_to;
          break;
        case EVENT_CANCEL:
          s = cancel_values(fill_to, t1, rate, control_rate, fill_to_end, ev, p, i, values, s);
          break;
        case EVENT_SET_TARGET:
          s = set_target(fill_to, t1, v1, rate, control_rate, fill_to_end, ev, values, s);
          break;
        case EVENT_CURVE:
          s = value_curve(fill_to, t1, rate, start, end, fill_to_end, ev, values, s);
          break;
        default: break;
      }
    }
  }
  if (skipped > 0) remove_old(p, skipped, true);
  fill(values, s.write, count, s.value);
  return values[count - 1];
}

// Chrome's `HasSampleAccurateValues`: whether this quantum needs the timeline
// run per frame, which a connected input always does.
bool tsi_audio_param_automated(AudioParam *p, AudioEngine *e) {
  if (p->inputs) return true;
  if (!try_lock(p)) return true;
  bool answer = false;
  const int32_t n = p->nevents;
  if (n == 0) goto out;
  {
    const int64_t frame = atomic_load_explicit(&e->frame, memory_order_relaxed);
    const double rate = (double)e->rate;
    const double quantum_end = (double)(frame + e->quantum) / rate;
    const AudioEvent *first = &p->events[0];
    if (first->time > quantum_end &&
        (first->type == EVENT_SET_TARGET || first->type == EVENT_SET_VALUE || first->type == EVENT_CURVE))
      goto out;
    if (n >= 2) {
      answer = true;
      goto out;
    }
    switch (first->type) {
      case EVENT_SET_TARGET: answer = first->time <= quantum_end; break;
      case EVENT_SET_VALUE:
      case EVENT_LINEAR:
      case EVENT_EXPONENTIAL:
      case EVENT_CANCEL:
      case EVENT_CURVE_END: answer = !(first->time < (double)frame / rate); break;
      case EVENT_CURVE: {
        double now = (double)frame / rate;
        answer = first->time <= now && now < first->time + first->duration;
        break;
      }
      default: break;
    }
  }
out:
  unlock(p);
  return answer;
}

// Chrome's `ValueForContextTime`: the timeline's value at the start of this
// quantum, with one parameter change per quantum.
static float value_for_context_time(AudioParam *p, AudioEngine *e, float def, bool *has) {
  *has = false;
  if (!try_lock(p)) return def;
  const int64_t frame = atomic_load_explicit(&e->frame, memory_order_relaxed);
  const double rate = (double)e->rate;
  if (p->nevents == 0 || (double)frame / rate < p->events[0].time) {
    unlock(p);
    return def;
  }
  float value;
  float out = values_for_range(p, (size_t)frame, (size_t)frame + 1, def, &value, 1, rate,
                               rate / e->quantum, e->quantum);
  unlock(p);
  *has = true;
  return out;
}

// The sum of every connection into this parameter, down-mixed to mono and
// added into `values`. Each connection's output is read once here, which is
// what lets its storage go back to the pool.
static void add_inputs(AudioParam *p, AudioEngine *e, float *values) {
  for (AudioEdge *edge = p->inputs; edge; edge = edge->next_in) {
    const AudioBus *bus = tsi_audio_source(edge);
    if (!bus->silent && bus->channels > 0) {
      AudioBus mono = {.channels = 1, .silent = false};
      mono.ch[0] = values;
      tsi_audio_mix(e, &mono, bus, INTERPRET_SPEAKERS);
    }
    tsi_audio_consumed(e, edge);
  }
}

static void handle_nan(float *values, int32_t n, float def) {
  for (int32_t i = 0; i < n; i++)
    if (isnan(values[i])) values[i] = def;
}

static void clip(float *values, int32_t n, float lo, float hi) {
  for (int32_t i = 0; i < n; i++) values[i] = clamp_float(values[i], lo, hi);
}

// Chrome's `CalculateFinalValues`. A k-rate value with nothing connected is
// the timeline's own, unclamped, which is what the page computes with; the
// intrinsic value it leaves behind is clamped.
void tsi_audio_param_render(AudioParam *p, AudioEngine *e) {
  const int32_t n = e->quantum;
  float *values = p->values;
  const bool sample_accurate = p->a_rate && tsi_audio_param_automated(p, e);
  const float intrinsic = atomic_load_explicit(&p->intrinsic, memory_order_relaxed);
  if (sample_accurate) {
    if (try_lock(p)) {
      const int64_t frame = atomic_load_explicit(&e->frame, memory_order_relaxed);
      const double rate = (double)e->rate;
      float last = values_for_range(p, (size_t)frame, (size_t)(frame + n), intrinsic, values,
                                    (size_t)n, rate, rate, n);
      unlock(p);
      clip(values, n, p->min, p->max);
      atomic_store_explicit(&p->intrinsic, clamp_float(last, p->min, p->max), memory_order_relaxed);
    } else {
      fill(values, 0, (size_t)n, intrinsic);
    }
  } else {
    bool has;
    float v = value_for_context_time(p, e, intrinsic, &has);
    atomic_store_explicit(&p->intrinsic, clamp_float(v, p->min, p->max), memory_order_relaxed);
    if (!p->inputs) {
      p->constant = true;
      p->last = v;
      return;
    }
    fill(values, 0, (size_t)n, v);
  }
  if (p->inputs) {
    add_inputs(p, e, values);
    if (!sample_accurate) fill(values, 1, (size_t)n, values[0]);
    handle_nan(values, n, p->default_value);
    clip(values, n, p->min, p->max);
  }
  p->constant = !sample_accurate;
  p->last = values[0];
}

float tsi_audio_param_final(const AudioParam *p) { return p->last; }
