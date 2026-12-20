/* shim.c — Zero-overhead C17 binding shim for `@ferrits/box2d` (Box2D v3.3.0). */

#include "box2d_abi.h"

#include <box2d/box2d.h>
#include "body.h"
#include "physics_world.h"
#include "solver_set.h"
#include <stdatomic.h>
#include <stdio.h>

_Static_assert(B2_MAX_WORLDS <= 128, "world0 must fit in 7 bits for lossless i53 packing");

/* Declared in vendor/src/simd.c */
extern int b2GetSIMDWidth(void);

typedef struct {
  b2WorldId id;
  bool      destroyed;
} b2w_world;

static const ferrits_type_tag B2W_WORLD_TAG = { "box2d.World" };
static _Atomic int32_t       b2w_live_worlds = 0;

/* Direct table of live b2World pointers indexed by world0 (0..B2_MAX_WORLDS-1).
 * Avoids `imul $sizeof(b2World)` and enables single-lookup validated reads
 * without triggering Box2D debug assertions on destroyed worlds. */
static _Atomic(b2World *) b2w_world_ptrs[B2_MAX_WORLDS];

/* Lossless 53-bit handle packing:
 *   bits  0..29: index1 (30 bits)
 *   bits 30..36: world0 (7 bits)
 *   bits 37..52: generation (16 bits)
 */
static inline int64_t b2w_pack_body(b2BodyId id) {
  return (int64_t)((uint64_t)(uint32_t)id.index1
                 | ((uint64_t)(id.world0 & 0x7Fu) << 30)
                 | ((uint64_t)id.generation << 37));
}

static inline b2BodyId b2w_unpack_body(int64_t packed) {
  uint64_t u = (uint64_t)packed;
  b2BodyId id = {
    .index1     = (int32_t)(u & 0x3FFFFFFFu),
    .world0     = (uint16_t)((u >> 30) & 0x7Fu),
    .generation = (uint16_t)(u >> 37),
  };
  return id;
}

static inline int64_t b2w_pack_shape(b2ShapeId id) {
  return (int64_t)((uint64_t)(uint32_t)id.index1
                 | ((uint64_t)(id.world0 & 0x7Fu) << 30)
                 | ((uint64_t)id.generation << 37));
}

static inline b2ShapeId b2w_unpack_shape(int64_t packed) {
  uint64_t u = (uint64_t)packed;
  b2ShapeId id = {
    .index1     = (int32_t)(u & 0x3FFFFFFFu),
    .world0     = (uint16_t)((u >> 30) & 0x7Fu),
    .generation = (uint16_t)(u >> 37),
  };
  return id;
}

static inline int64_t b2w_pack_joint(b2JointId id) {
  return (int64_t)((uint64_t)(uint32_t)id.index1
                 | ((uint64_t)(id.world0 & 0x7Fu) << 30)
                 | ((uint64_t)id.generation << 37));
}

static inline b2JointId b2w_unpack_joint(int64_t packed) {
  uint64_t u = (uint64_t)packed;
  b2JointId id = {
    .index1     = (int32_t)(u & 0x3FFFFFFFu),
    .world0     = (uint16_t)((u >> 30) & 0x7Fu),
    .generation = (uint16_t)(u >> 37),
  };
  return id;
}

/* Single-lookup validated bodySim pointer (zero duplicate world/body indexing). */
static inline const b2BodySim *b2w_lookup_body_sim(int64_t packed) {
  uint64_t u = (uint64_t)packed;
  uint32_t idx0 = (uint32_t)(u & 0x3FFFFFFFu) - 1u;
  uint32_t world0 = (uint32_t)((u >> 30) & 0x7Fu);
  uint16_t gen = (uint16_t)(u >> 37);
  b2World *world = atomic_load_explicit(&b2w_world_ptrs[world0], memory_order_relaxed);
  if (FERRITS_UNLIKELY(world == NULL || idx0 >= (uint32_t)world->bodies.count)) {
    return NULL;
  }
  const b2Body *body = world->bodies.data + idx0;
  int32_t set_idx = body->setIndex;
  if (FERRITS_UNLIKELY(set_idx == B2_NULL_INDEX || body->generation != gen)) {
    return NULL;
  }
  const b2SolverSet *set = world->solverSets.data + set_idx;
  return set->bodySims.data + body->localIndex;
}

static void b2w_world_finalize(void *ptr, void *hint) {
  (void)hint;
  b2w_world *w = (b2w_world *)ptr;
  if (w != NULL && !w->destroyed) {
    w->destroyed = true;
    uint32_t idx0 = (uint32_t)w->id.index1 - 1u;
    if (idx0 < B2_MAX_WORLDS) {
      atomic_store_explicit(&b2w_world_ptrs[idx0], NULL, memory_order_relaxed);
    }
    if (b2World_IsValid(w->id)) {
      b2DestroyWorld(w->id);
    }
    atomic_fetch_sub(&b2w_live_worlds, 1);
  }
}

static b2w_world *b2w_require_world(ferrits_ext handle) {
  b2w_world *w = (b2w_world *)ferrits_ext_get(handle, &B2W_WORLD_TAG);
  if (FERRITS_UNLIKELY(w == NULL || w->destroyed || !b2World_IsValid(w->id))) {
    ferrits_throw_error("box2d: world has already been destroyed");
  }
  return w;
}

static b2BodyId b2w_require_body(int64_t raw_id) {
  b2BodyId id = b2w_unpack_body(raw_id);
  if (FERRITS_UNLIKELY(!b2Body_IsValid(id))) {
    ferrits_throw_error("box2d: invalid or destroyed body handle");
  }
  return id;
}

static b2ShapeDef b2w_make_shape_def(float density, float friction,
                                     float restitution, bool is_sensor) {
  b2ShapeDef def = b2DefaultShapeDef();
  def.density = density;
  def.material.friction = friction;
  def.material.restitution = restitution;
  def.isSensor = is_sensor;
  return def;
}

/* ----------------------------------------------------- Diagnostics & version */

ferrits_str b2w_version(void) {
  b2Version v = b2GetVersion();
  char buf[48];
  int n = snprintf(buf, sizeof(buf), "%d.%d.%d", v.major, v.minor, v.revision);
  return ferrits_str_new(buf, n > 0 ? (size_t)n : 0);
}

int32_t b2w_simd_width(void) {
  return (int32_t)b2GetSIMDWidth();
}

int32_t b2w_alive_worlds(void) {
  return atomic_load(&b2w_live_worlds);
}

/* ---------------------------------------------------------- World lifecycle */

ferrits_ext b2w_world_create(float gx, float gy, int32_t worker_count) {
  b2WorldDef def = b2DefaultWorldDef();
  def.gravity = (b2Vec2){ gx, gy };
  if (worker_count > 0) {
    def.workerCount = worker_count;
  }

  void *storage = NULL;
  ferrits_ext ext = ferrits_ext_alloc(sizeof(b2w_world), &B2W_WORLD_TAG,
                                    b2w_world_finalize, NULL, &storage);
  b2w_world *w = (b2w_world *)storage;
  w->id = b2CreateWorld(&def);
  w->destroyed = false;
  uint32_t idx0 = (uint32_t)w->id.index1 - 1u;
  if (idx0 < B2_MAX_WORLDS) {
    atomic_store_explicit(&b2w_world_ptrs[idx0], b2GetWorld((int)idx0), memory_order_relaxed);
  }
  atomic_fetch_add(&b2w_live_worlds, 1);
  return ext;
}

uint32_t b2w_world_get_id(ferrits_ext world) {
  b2w_world *w = (b2w_world *)ferrits_ext_get(world, &B2W_WORLD_TAG);
  if (FERRITS_UNLIKELY(w == NULL || w->destroyed)) {
    return 0;
  }
  return b2StoreWorldId(w->id);
}

void b2w_world_destroy(ferrits_ext world) {
  b2w_world *w = (b2w_world *)ferrits_ext_get(world, &B2W_WORLD_TAG);
  if (w != NULL && !w->destroyed) {
    w->destroyed = true;
    uint32_t idx0 = (uint32_t)w->id.index1 - 1u;
    if (idx0 < B2_MAX_WORLDS) {
      atomic_store_explicit(&b2w_world_ptrs[idx0], NULL, memory_order_relaxed);
    }
    if (b2World_IsValid(w->id)) {
      b2DestroyWorld(w->id);
    }
    atomic_fetch_sub(&b2w_live_worlds, 1);
  }
}

bool b2w_world_is_valid(ferrits_ext world) {
  b2w_world *w = (b2w_world *)ferrits_ext_get(world, &B2W_WORLD_TAG);
  return w != NULL && !w->destroyed && b2World_IsValid(w->id);
}

void b2w_world_step(ferrits_ext world, float time_step, int32_t sub_step_count) {
  b2w_world *w = b2w_require_world(world);
  if (sub_step_count < 1) {
    sub_step_count = 1;
  }
  b2World_Step(w->id, time_step, sub_step_count);
}

void b2w_world_set_gravity(ferrits_ext world, float gx, float gy) {
  b2w_world *w = b2w_require_world(world);
  b2World_SetGravity(w->id, (b2Vec2){ gx, gy });
}

void b2w_world_get_gravity(ferrits_ext world, float * restrict out_xy, size_t out_xy_len) {
  b2w_world *w = b2w_require_world(world);
  if (FERRITS_UNLIKELY(out_xy_len < 2 || out_xy == NULL)) {
    ferrits_throw_range_error("box2d: getGravity output slice requires length >= 2");
  }
  b2Vec2 g = b2World_GetGravity(w->id);
  out_xy[0] = g.x;
  out_xy[1] = g.y;
}

int64_t b2w_world_cast_ray_closest(uint32_t world_id,
                                   float ox, float oy,
                                   float tx, float ty,
                                   float * restrict out5, size_t out5_len) {
  b2WorldId wid = b2LoadWorldId(world_id);
  uint32_t idx0 = (uint32_t)wid.index1 - 1u;
  if (FERRITS_UNLIKELY(idx0 >= B2_MAX_WORLDS || out5_len < 5 || out5 == NULL)) {
    return 0;
  }
  b2World *w = atomic_load_explicit(&b2w_world_ptrs[idx0], memory_order_relaxed);
  if (FERRITS_UNLIKELY(w == NULL || w->generation != wid.generation)) {
    return 0;
  }
  b2QueryFilter filter = b2DefaultQueryFilter();
  b2RayResult res = b2World_CastRayClosest(
      wid, (b2Pos){ ox, oy }, (b2Vec2){ tx, ty }, filter);
  if (!res.hit) {
    return 0;
  }
  out5[0] = (float)res.point.x;
  out5[1] = (float)res.point.y;
  out5[2] = res.normal.x;
  out5[3] = res.normal.y;
  out5[4] = res.fraction;
  b2BodyId hit_body = b2Shape_GetBody(res.shapeId);
  return b2w_pack_body(hit_body);
}

/* ------------------------------------------------------------------- Bodies */

int64_t b2w_body_create(ferrits_ext world,
                        int32_t body_type,
                        float x, float y, float angle,
                        bool fixed_rotation,
                        float linear_damping,
                        float angular_damping,
                        float gravity_scale,
                        bool is_bullet) {
  b2w_world *w = b2w_require_world(world);
  if (FERRITS_UNLIKELY(body_type < 0 || body_type >= b2_bodyTypeCount)) {
    ferrits_throw_range_error("box2d: invalid BodyType");
  }
  b2BodyDef def = b2DefaultBodyDef();
  def.type = (b2BodyType)body_type;
  def.position = (b2Pos){ x, y };
  def.rotation = b2MakeRot(angle);
  def.fixedRotation = fixed_rotation;
  def.linearDamping = linear_damping;
  def.angularDamping = angular_damping;
  def.gravityScale = gravity_scale;
  def.isBullet = is_bullet;
  b2BodyId id = b2CreateBody(w->id, &def);
  return b2w_pack_body(id);
}

void b2w_body_destroy(int64_t body_id) {
  b2BodyId id = b2w_unpack_body(body_id);
  if (b2Body_IsValid(id)) {
    b2DestroyBody(id);
  }
}

bool b2w_body_is_valid(int64_t body_id) {
  return b2w_lookup_body_sim(body_id) != NULL;
}

bool b2w_body_is_awake(int64_t body_id) {
  b2BodyId id = b2w_unpack_body(body_id);
  if (FERRITS_UNLIKELY(!b2Body_IsValid(id))) return false;
  return b2Body_IsAwake(id);
}

void b2w_body_set_awake(int64_t body_id, bool awake) {
  b2BodyId id = b2w_unpack_body(body_id);
  if (FERRITS_LIKELY(b2Body_IsValid(id))) {
    b2Body_SetAwake(id, awake);
  }
}

float b2w_body_get_mass(int64_t body_id) {
  b2BodyId id = b2w_unpack_body(body_id);
  if (FERRITS_UNLIKELY(!b2Body_IsValid(id))) return 0.0f;
  return b2Body_GetMass(id);
}

float b2w_body_get_x(int64_t body_id) {
  const b2BodySim *sim = b2w_lookup_body_sim(body_id);
  return FERRITS_LIKELY(sim != NULL) ? (float)sim->transform.p.x : 0.0f;
}

float b2w_body_get_y(int64_t body_id) {
  const b2BodySim *sim = b2w_lookup_body_sim(body_id);
  return FERRITS_LIKELY(sim != NULL) ? (float)sim->transform.p.y : 0.0f;
}

float b2w_body_get_angle(int64_t body_id) {
  const b2BodySim *sim = b2w_lookup_body_sim(body_id);
  return FERRITS_LIKELY(sim != NULL) ? b2Rot_GetAngle(sim->transform.q) : 0.0f;
}

void b2w_body_get_position(int64_t body_id, float * restrict out2, size_t out2_len) {
  if (FERRITS_UNLIKELY(out2_len < 2 || out2 == NULL)) return;
  const b2BodySim *sim = b2w_lookup_body_sim(body_id);
  if (FERRITS_LIKELY(sim != NULL)) {
    out2[0] = (float)sim->transform.p.x;
    out2[1] = (float)sim->transform.p.y;
  }
}

void b2w_body_get_transform(int64_t body_id, float * restrict out3, size_t out3_len) {
  if (FERRITS_UNLIKELY(out3_len < 3 || out3 == NULL)) return;
  const b2BodySim *sim = b2w_lookup_body_sim(body_id);
  if (FERRITS_LIKELY(sim != NULL)) {
    out3[0] = (float)sim->transform.p.x;
    out3[1] = (float)sim->transform.p.y;
    out3[2] = b2Rot_GetAngle(sim->transform.q);
  }
}

void b2w_body_set_transform(int64_t body_id, float x, float y, float angle) {
  b2BodyId id = b2w_unpack_body(body_id);
  if (FERRITS_LIKELY(b2Body_IsValid(id))) {
    b2Body_SetTransform(id, (b2Pos){ x, y }, b2MakeRot(angle));
  }
}

void b2w_body_get_linear_velocity(int64_t body_id, float * restrict out2, size_t out2_len) {
  b2BodyId id = b2w_unpack_body(body_id);
  if (FERRITS_UNLIKELY(out2_len < 2 || out2 == NULL || !b2Body_IsValid(id))) return;
  b2Vec2 v = b2Body_GetLinearVelocity(id);
  out2[0] = v.x;
  out2[1] = v.y;
}

void b2w_body_set_linear_velocity(int64_t body_id, float vx, float vy) {
  b2BodyId id = b2w_unpack_body(body_id);
  if (FERRITS_LIKELY(b2Body_IsValid(id))) {
    b2Body_SetLinearVelocity(id, (b2Vec2){ vx, vy });
  }
}

float b2w_body_get_angular_velocity(int64_t body_id) {
  b2BodyId id = b2w_unpack_body(body_id);
  if (FERRITS_UNLIKELY(!b2Body_IsValid(id))) return 0.0f;
  return b2Body_GetAngularVelocity(id);
}

void b2w_body_set_angular_velocity(int64_t body_id, float omega) {
  b2BodyId id = b2w_unpack_body(body_id);
  if (FERRITS_LIKELY(b2Body_IsValid(id))) {
    b2Body_SetAngularVelocity(id, omega);
  }
}

void b2w_body_apply_force_to_center(int64_t body_id, float fx, float fy, bool wake) {
  b2BodyId id = b2w_unpack_body(body_id);
  if (FERRITS_LIKELY(b2Body_IsValid(id))) {
    b2Body_ApplyForceToCenter(id, (b2Vec2){ fx, fy }, wake);
  }
}

void b2w_body_apply_linear_impulse_to_center(int64_t body_id, float ix, float iy, bool wake) {
  b2BodyId id = b2w_unpack_body(body_id);
  if (FERRITS_LIKELY(b2Body_IsValid(id))) {
    b2Body_ApplyLinearImpulseToCenter(id, (b2Vec2){ ix, iy }, wake);
  }
}

void b2w_body_apply_linear_impulse(int64_t body_id, float ix, float iy,
                                   float px, float py, bool wake) {
  b2BodyId id = b2w_unpack_body(body_id);
  if (FERRITS_LIKELY(b2Body_IsValid(id))) {
    b2Body_ApplyLinearImpulse(id, (b2Vec2){ ix, iy }, (b2Pos){ px, py }, wake);
  }
}

void b2w_body_apply_torque(int64_t body_id, float torque, bool wake) {
  b2BodyId id = b2w_unpack_body(body_id);
  if (FERRITS_LIKELY(b2Body_IsValid(id))) {
    b2Body_ApplyTorque(id, torque, wake);
  }
}

/* ------------------------------------------------------------------- Shapes */

int64_t b2w_shape_add_box(int64_t body_id,
                          float hx, float hy,
                          float density, float friction, float restitution,
                          bool is_sensor) {
  b2BodyId bid = b2w_require_body(body_id);
  b2ShapeDef def = b2w_make_shape_def(density, friction, restitution, is_sensor);
  b2Polygon poly = b2MakeBox(hx, hy);
  b2ShapeId sid = b2CreatePolygonShape(bid, &def, &poly);
  return b2w_pack_shape(sid);
}

int64_t b2w_shape_add_circle(int64_t body_id,
                             float cx, float cy, float radius,
                             float density, float friction, float restitution,
                             bool is_sensor) {
  b2BodyId bid = b2w_require_body(body_id);
  b2ShapeDef def = b2w_make_shape_def(density, friction, restitution, is_sensor);
  b2Circle circle = { .center = { cx, cy }, .radius = radius };
  b2ShapeId sid = b2CreateCircleShape(bid, &def, &circle);
  return b2w_pack_shape(sid);
}

int64_t b2w_shape_add_capsule(int64_t body_id,
                              float c1x, float c1y, float c2x, float c2y, float radius,
                              float density, float friction, float restitution,
                              bool is_sensor) {
  b2BodyId bid = b2w_require_body(body_id);
  b2ShapeDef def = b2w_make_shape_def(density, friction, restitution, is_sensor);
  b2Capsule capsule = { .center1 = { c1x, c1y }, .center2 = { c2x, c2y }, .radius = radius };
  b2ShapeId sid = b2CreateCapsuleShape(bid, &def, &capsule);
  return b2w_pack_shape(sid);
}

void b2w_shape_destroy(int64_t shape_id, bool update_body_mass) {
  b2ShapeId sid = b2w_unpack_shape(shape_id);
  if (b2Shape_IsValid(sid)) {
    b2DestroyShape(sid, update_body_mass);
  }
}

/* ------------------------------------------------------------------- Joints */

int64_t b2w_joint_create_distance(ferrits_ext world,
                                  int64_t body_a, int64_t body_b,
                                  float ax, float ay, float bx, float by,
                                  float length,
                                  bool enable_spring, float hertz, float damping_ratio,
                                  bool collide_connected) {
  b2w_world *w = b2w_require_world(world);
  b2DistanceJointDef def = b2DefaultDistanceJointDef();
  def.base.bodyIdA = b2w_require_body(body_a);
  def.base.bodyIdB = b2w_require_body(body_b);
  def.base.localFrameA.p = (b2Vec2){ ax, ay };
  def.base.localFrameB.p = (b2Vec2){ bx, by };
  def.base.collideConnected = collide_connected;
  def.length = length;
  def.enableSpring = enable_spring;
  def.hertz = hertz;
  def.dampingRatio = damping_ratio;
  b2JointId jid = b2CreateDistanceJoint(w->id, &def);
  return b2w_pack_joint(jid);
}

int64_t b2w_joint_create_revolute(ferrits_ext world,
                                  int64_t body_a, int64_t body_b,
                                  float ax, float ay, float bx, float by,
                                  bool enable_limit, float lower_angle, float upper_angle,
                                  bool enable_motor, float max_motor_torque, float motor_speed,
                                  bool collide_connected) {
  b2w_world *w = b2w_require_world(world);
  b2RevoluteJointDef def = b2DefaultRevoluteJointDef();
  def.base.bodyIdA = b2w_require_body(body_a);
  def.base.bodyIdB = b2w_require_body(body_b);
  def.base.localFrameA.p = (b2Vec2){ ax, ay };
  def.base.localFrameB.p = (b2Vec2){ bx, by };
  def.base.collideConnected = collide_connected;
  def.enableLimit = enable_limit;
  def.lowerAngle = lower_angle;
  def.upperAngle = upper_angle;
  def.enableMotor = enable_motor;
  def.maxMotorTorque = max_motor_torque;
  def.motorSpeed = motor_speed;
  b2JointId jid = b2CreateRevoluteJoint(w->id, &def);
  return b2w_pack_joint(jid);
}

void b2w_joint_destroy(int64_t joint_id) {
  b2JointId jid = b2w_unpack_joint(joint_id);
  if (b2Joint_IsValid(jid)) {
    b2DestroyJoint(jid);
  }
}

/* ------------------------------------------------------- Batched readbacks */

int32_t b2w_read_positions(const double * restrict body_ids, size_t body_ids_len,
                           float * restrict out_xy, size_t out_xy_len) {
  size_t count = body_ids_len;
  size_t cap = out_xy_len / 2;
  if (count > cap) {
    count = cap;
  }
  if (count == 0 || body_ids == NULL || out_xy == NULL) {
    return 0;
  }
  int32_t written = 0;
  for (size_t i = 0; i < count; ++i) {
    const b2BodySim *sim = b2w_lookup_body_sim((int64_t)body_ids[i]);
    if (FERRITS_UNLIKELY(sim == NULL)) {
      continue;
    }
    size_t base = (size_t)written * 2;
    out_xy[base + 0] = (float)sim->transform.p.x;
    out_xy[base + 1] = (float)sim->transform.p.y;
    written++;
  }
  return written;
}

int32_t b2w_read_transforms(const double * restrict body_ids, size_t body_ids_len,
                            float * restrict out_xya, size_t out_xya_len) {
  size_t count = body_ids_len;
  size_t cap = out_xya_len / 3;
  if (count > cap) {
    count = cap;
  }
  if (count == 0 || body_ids == NULL || out_xya == NULL) {
    return 0;
  }
  int32_t written = 0;
  for (size_t i = 0; i < count; ++i) {
    const b2BodySim *sim = b2w_lookup_body_sim((int64_t)body_ids[i]);
    if (FERRITS_UNLIKELY(sim == NULL)) {
      continue;
    }
    size_t base = (size_t)written * 3;
    out_xya[base + 0] = (float)sim->transform.p.x;
    out_xya[base + 1] = (float)sim->transform.p.y;
    out_xya[base + 2] = b2Rot_GetAngle(sim->transform.q);
    written++;
  }
  return written;
}
