/* shim.c — Zero-overhead C17 binding shim for `@ferrits/box3d` (Box3D v0.2.0). */

#include "box3d_abi.h"

#include <box3d/box3d.h>
#include "body.h"
#include "physics_world.h"
#include "solver_set.h"
#include <stdatomic.h>
#include <stdio.h>

_Static_assert(B3_MAX_WORLDS <= 128, "world0 must fit in 7 bits for lossless i53 packing");

/* Declared in vendor/src/simd.c */
extern int b3GetSIMDWidth(void);

typedef struct {
  b3WorldId id;
  bool      destroyed;
} b3w_world;

static const ferrits_type_tag B3W_WORLD_TAG = { "box3d.World" };
static _Atomic int32_t       b3w_live_worlds = 0;

/* Direct table of live b3World pointers indexed by world0 (0..B3_MAX_WORLDS-1). */
static _Atomic(b3World *) b3w_world_ptrs[B3_MAX_WORLDS];

/* Lossless 53-bit handle packing:
 *   bits  0..29: index1 (30 bits)
 *   bits 30..36: world0 (7 bits)
 *   bits 37..52: generation (16 bits)
 */
static inline int64_t b3w_pack_body(b3BodyId id) {
  return (int64_t)((uint64_t)(uint32_t)id.index1
                 | ((uint64_t)(id.world0 & 0x7Fu) << 30)
                 | ((uint64_t)id.generation << 37));
}

static inline b3BodyId b3w_unpack_body(int64_t packed) {
  uint64_t u = (uint64_t)packed;
  b3BodyId id = {
    .index1     = (int32_t)(u & 0x3FFFFFFFu),
    .world0     = (uint16_t)((u >> 30) & 0x7Fu),
    .generation = (uint16_t)(u >> 37),
  };
  return id;
}

static inline int64_t b3w_pack_shape(b3ShapeId id) {
  return (int64_t)((uint64_t)(uint32_t)id.index1
                 | ((uint64_t)(id.world0 & 0x7Fu) << 30)
                 | ((uint64_t)id.generation << 37));
}

static inline b3ShapeId b3w_unpack_shape(int64_t packed) {
  uint64_t u = (uint64_t)packed;
  b3ShapeId id = {
    .index1     = (int32_t)(u & 0x3FFFFFFFu),
    .world0     = (uint16_t)((u >> 30) & 0x7Fu),
    .generation = (uint16_t)(u >> 37),
  };
  return id;
}

static inline int64_t b3w_pack_joint(b3JointId id) {
  return (int64_t)((uint64_t)(uint32_t)id.index1
                 | ((uint64_t)(id.world0 & 0x7Fu) << 30)
                 | ((uint64_t)id.generation << 37));
}

static inline b3JointId b3w_unpack_joint(int64_t packed) {
  uint64_t u = (uint64_t)packed;
  b3JointId id = {
    .index1     = (int32_t)(u & 0x3FFFFFFFu),
    .world0     = (uint16_t)((u >> 30) & 0x7Fu),
    .generation = (uint16_t)(u >> 37),
  };
  return id;
}

/* Single-lookup validated bodySim pointer (zero duplicate world/body indexing). */
static inline const b3BodySim *b3w_lookup_body_sim(int64_t packed) {
  uint64_t u = (uint64_t)packed;
  uint32_t idx0 = (uint32_t)(u & 0x3FFFFFFFu) - 1u;
  uint32_t world0 = (uint32_t)((u >> 30) & 0x7Fu);
  uint16_t gen = (uint16_t)(u >> 37);
  b3World *world = atomic_load_explicit(&b3w_world_ptrs[world0], memory_order_relaxed);
  if (FERRITS_UNLIKELY(world == NULL || idx0 >= (uint32_t)world->bodies.count)) {
    return NULL;
  }
  const b3Body *body = world->bodies.data + idx0;
  int32_t set_idx = body->setIndex;
  if (FERRITS_UNLIKELY(set_idx == B3_NULL_INDEX || body->generation != gen)) {
    return NULL;
  }
  const b3SolverSet *set = b3GetSolverSet(world, set_idx);
  return set->bodySims.data + body->localIndex;
}

static void b3w_world_finalize(void *ptr, void *hint) {
  (void)hint;
  b3w_world *w = (b3w_world *)ptr;
  if (w != NULL && !w->destroyed) {
    w->destroyed = true;
    uint32_t idx0 = (uint32_t)w->id.index1 - 1u;
    if (idx0 < B3_MAX_WORLDS) {
      atomic_store_explicit(&b3w_world_ptrs[idx0], NULL, memory_order_relaxed);
    }
    if (b3World_IsValid(w->id)) {
      b3DestroyWorld(w->id);
    }
    atomic_fetch_sub(&b3w_live_worlds, 1);
  }
}

static b3w_world *b3w_require_world(ferrits_ext handle) {
  b3w_world *w = (b3w_world *)ferrits_ext_get(handle, &B3W_WORLD_TAG);
  if (FERRITS_UNLIKELY(w == NULL || w->destroyed || !b3World_IsValid(w->id))) {
    ferrits_throw_error("box3d: world has already been destroyed");
  }
  return w;
}

static b3BodyId b3w_require_body(int64_t raw_id) {
  b3BodyId id = b3w_unpack_body(raw_id);
  if (FERRITS_UNLIKELY(!b3Body_IsValid(id))) {
    ferrits_throw_error("box3d: invalid or destroyed body handle");
  }
  return id;
}

static b3ShapeDef b3w_make_shape_def(float density, float friction,
                                     float restitution, bool is_sensor) {
  b3ShapeDef def = b3DefaultShapeDef();
  def.density = density;
  def.baseMaterial.friction = friction;
  def.baseMaterial.restitution = restitution;
  def.isSensor = is_sensor;
  return def;
}

static b3Quat b3w_make_quat(float qx, float qy, float qz, float qw) {
  b3Quat q = { .v = { qx, qy, qz }, .s = qw };
  return b3NormalizeQuat(q);
}

/* ----------------------------------------------------- Diagnostics & version */

ferrits_str b3w_version(void) {
  b3Version v = b3GetVersion();
  char buf[48];
  int n = snprintf(buf, sizeof(buf), "%d.%d.%d", v.major, v.minor, v.revision);
  return ferrits_str_new(buf, n > 0 ? (size_t)n : 0);
}

int32_t b3w_simd_width(void) {
  return (int32_t)b3GetSIMDWidth();
}

int32_t b3w_alive_worlds(void) {
  return atomic_load(&b3w_live_worlds);
}

/* ---------------------------------------------------------- World lifecycle */

ferrits_ext b3w_world_create(float gx, float gy, float gz, int32_t worker_count) {
  b3WorldDef def = b3DefaultWorldDef();
  def.gravity = (b3Vec3){ gx, gy, gz };
  if (worker_count > 0) {
    def.workerCount = (uint32_t)worker_count;
  }

  void *storage = NULL;
  ferrits_ext ext = ferrits_ext_alloc(sizeof(b3w_world), &B3W_WORLD_TAG,
                                    b3w_world_finalize, NULL, &storage);
  b3w_world *w = (b3w_world *)storage;
  w->id = b3CreateWorld(&def);
  w->destroyed = false;
  uint32_t idx0 = (uint32_t)w->id.index1 - 1u;
  if (idx0 < B3_MAX_WORLDS) {
    atomic_store_explicit(&b3w_world_ptrs[idx0], b3GetWorld((int)idx0), memory_order_relaxed);
  }
  atomic_fetch_add(&b3w_live_worlds, 1);
  return ext;
}

uint32_t b3w_world_get_id(ferrits_ext world) {
  b3w_world *w = (b3w_world *)ferrits_ext_get(world, &B3W_WORLD_TAG);
  if (FERRITS_UNLIKELY(w == NULL || w->destroyed)) {
    return 0;
  }
  return b3StoreWorldId(w->id);
}

void b3w_world_destroy(ferrits_ext world) {
  b3w_world *w = (b3w_world *)ferrits_ext_get(world, &B3W_WORLD_TAG);
  if (w != NULL && !w->destroyed) {
    w->destroyed = true;
    uint32_t idx0 = (uint32_t)w->id.index1 - 1u;
    if (idx0 < B3_MAX_WORLDS) {
      atomic_store_explicit(&b3w_world_ptrs[idx0], NULL, memory_order_relaxed);
    }
    if (b3World_IsValid(w->id)) {
      b3DestroyWorld(w->id);
    }
    atomic_fetch_sub(&b3w_live_worlds, 1);
  }
}

bool b3w_world_is_valid(ferrits_ext world) {
  b3w_world *w = (b3w_world *)ferrits_ext_get(world, &B3W_WORLD_TAG);
  return w != NULL && !w->destroyed && b3World_IsValid(w->id);
}

void b3w_world_step(ferrits_ext world, float time_step, int32_t sub_step_count) {
  b3w_world *w = b3w_require_world(world);
  if (sub_step_count < 1) {
    sub_step_count = 1;
  }
  b3World_Step(w->id, time_step, sub_step_count);
}

void b3w_world_set_gravity(ferrits_ext world, float gx, float gy, float gz) {
  b3w_world *w = b3w_require_world(world);
  b3World_SetGravity(w->id, (b3Vec3){ gx, gy, gz });
}

void b3w_world_get_gravity(ferrits_ext world, float * restrict out_xyz, size_t out_xyz_len) {
  b3w_world *w = b3w_require_world(world);
  if (FERRITS_UNLIKELY(out_xyz_len < 3 || out_xyz == NULL)) {
    ferrits_throw_range_error("box3d: getGravity output slice requires length >= 3");
  }
  b3Vec3 g = b3World_GetGravity(w->id);
  out_xyz[0] = g.x;
  out_xyz[1] = g.y;
  out_xyz[2] = g.z;
}

int64_t b3w_world_cast_ray_closest(uint32_t world_id,
                                   float ox, float oy, float oz,
                                   float tx, float ty, float tz,
                                   float * restrict out7, size_t out7_len) {
  b3WorldId wid = b3LoadWorldId(world_id);
  uint32_t idx0 = (uint32_t)wid.index1 - 1u;
  if (FERRITS_UNLIKELY(idx0 >= B3_MAX_WORLDS || out7_len < 7 || out7 == NULL)) {
    return 0;
  }
  b3World *w = atomic_load_explicit(&b3w_world_ptrs[idx0], memory_order_relaxed);
  if (FERRITS_UNLIKELY(w == NULL || w->generation != wid.generation)) {
    return 0;
  }
  b3QueryFilter filter = b3DefaultQueryFilter();
  b3RayResult res = b3World_CastRayClosest(
      wid, (b3Pos){ ox, oy, oz }, (b3Vec3){ tx, ty, tz }, filter);
  if (!res.hit) {
    return 0;
  }
  out7[0] = (float)res.point.x;
  out7[1] = (float)res.point.y;
  out7[2] = (float)res.point.z;
  out7[3] = res.normal.x;
  out7[4] = res.normal.y;
  out7[5] = res.normal.z;
  out7[6] = res.fraction;
  b3BodyId hit_body = b3Shape_GetBody(res.shapeId);
  return b3w_pack_body(hit_body);
}

/* ------------------------------------------------------------------- Bodies */

int64_t b3w_body_create(ferrits_ext world,
                        int32_t body_type,
                        float x, float y, float z,
                        float qx, float qy, float qz, float qw,
                        bool fixed_rotation,
                        float linear_damping,
                        float angular_damping,
                        float gravity_scale,
                        bool is_bullet) {
  b3w_world *w = b3w_require_world(world);
  if (FERRITS_UNLIKELY(body_type < 0 || body_type >= b3_bodyTypeCount)) {
    ferrits_throw_range_error("box3d: invalid BodyType");
  }
  b3BodyDef def = b3DefaultBodyDef();
  def.type = (b3BodyType)body_type;
  def.position = (b3Pos){ x, y, z };
  def.rotation = b3w_make_quat(qx, qy, qz, qw);
  def.fixedRotation = fixed_rotation;
  def.linearDamping = linear_damping;
  def.angularDamping = angular_damping;
  def.gravityScale = gravity_scale;
  def.isBullet = is_bullet;
  b3BodyId id = b3CreateBody(w->id, &def);
  return b3w_pack_body(id);
}

void b3w_body_destroy(int64_t body_id) {
  b3BodyId id = b3w_unpack_body(body_id);
  if (b3Body_IsValid(id)) {
    b3DestroyBody(id);
  }
}

bool b3w_body_is_valid(int64_t body_id) {
  return b3w_lookup_body_sim(body_id) != NULL;
}

bool b3w_body_is_awake(int64_t body_id) {
  b3BodyId id = b3w_unpack_body(body_id);
  if (FERRITS_UNLIKELY(!b3Body_IsValid(id))) return false;
  return b3Body_IsAwake(id);
}

void b3w_body_set_awake(int64_t body_id, bool awake) {
  b3BodyId id = b3w_unpack_body(body_id);
  if (FERRITS_LIKELY(b3Body_IsValid(id))) {
    b3Body_SetAwake(id, awake);
  }
}

float b3w_body_get_mass(int64_t body_id) {
  b3BodyId id = b3w_unpack_body(body_id);
  if (FERRITS_UNLIKELY(!b3Body_IsValid(id))) return 0.0f;
  return b3Body_GetMass(id);
}

float b3w_body_get_x(int64_t body_id) {
  const b3BodySim *sim = b3w_lookup_body_sim(body_id);
  return FERRITS_LIKELY(sim != NULL) ? (float)sim->transform.p.x : 0.0f;
}

float b3w_body_get_y(int64_t body_id) {
  const b3BodySim *sim = b3w_lookup_body_sim(body_id);
  return FERRITS_LIKELY(sim != NULL) ? (float)sim->transform.p.y : 0.0f;
}

float b3w_body_get_z(int64_t body_id) {
  const b3BodySim *sim = b3w_lookup_body_sim(body_id);
  return FERRITS_LIKELY(sim != NULL) ? (float)sim->transform.p.z : 0.0f;
}

void b3w_body_get_position(int64_t body_id, float * restrict out3, size_t out3_len) {
  if (FERRITS_UNLIKELY(out3_len < 3 || out3 == NULL)) return;
  const b3BodySim *sim = b3w_lookup_body_sim(body_id);
  if (FERRITS_LIKELY(sim != NULL)) {
    out3[0] = (float)sim->transform.p.x;
    out3[1] = (float)sim->transform.p.y;
    out3[2] = (float)sim->transform.p.z;
  }
}

void b3w_body_get_transform(int64_t body_id, float * restrict out7, size_t out7_len) {
  if (FERRITS_UNLIKELY(out7_len < 7 || out7 == NULL)) return;
  const b3BodySim *sim = b3w_lookup_body_sim(body_id);
  if (FERRITS_LIKELY(sim != NULL)) {
    out7[0] = (float)sim->transform.p.x;
    out7[1] = (float)sim->transform.p.y;
    out7[2] = (float)sim->transform.p.z;
    out7[3] = sim->transform.q.v.x;
    out7[4] = sim->transform.q.v.y;
    out7[5] = sim->transform.q.v.z;
    out7[6] = sim->transform.q.s;
  }
}

void b3w_body_set_transform(int64_t body_id,
                            float x, float y, float z,
                            float qx, float qy, float qz, float qw) {
  b3BodyId id = b3w_unpack_body(body_id);
  if (FERRITS_LIKELY(b3Body_IsValid(id))) {
    b3Body_SetTransform(id, (b3Pos){ x, y, z }, b3w_make_quat(qx, qy, qz, qw));
  }
}

void b3w_body_get_linear_velocity(int64_t body_id, float * restrict out3, size_t out3_len) {
  b3BodyId id = b3w_unpack_body(body_id);
  if (FERRITS_UNLIKELY(out3_len < 3 || out3 == NULL || !b3Body_IsValid(id))) return;
  b3Vec3 v = b3Body_GetLinearVelocity(id);
  out3[0] = v.x;
  out3[1] = v.y;
  out3[2] = v.z;
}

void b3w_body_set_linear_velocity(int64_t body_id, float vx, float vy, float vz) {
  b3BodyId id = b3w_unpack_body(body_id);
  if (FERRITS_LIKELY(b3Body_IsValid(id))) {
    b3Body_SetLinearVelocity(id, (b3Vec3){ vx, vy, vz });
  }
}

void b3w_body_get_angular_velocity(int64_t body_id, float * restrict out3, size_t out3_len) {
  b3BodyId id = b3w_unpack_body(body_id);
  if (FERRITS_UNLIKELY(out3_len < 3 || out3 == NULL || !b3Body_IsValid(id))) return;
  b3Vec3 w = b3Body_GetAngularVelocity(id);
  out3[0] = w.x;
  out3[1] = w.y;
  out3[2] = w.z;
}

void b3w_body_set_angular_velocity(int64_t body_id, float wx, float wy, float wz) {
  b3BodyId id = b3w_unpack_body(body_id);
  if (FERRITS_LIKELY(b3Body_IsValid(id))) {
    b3Body_SetAngularVelocity(id, (b3Vec3){ wx, wy, wz });
  }
}

void b3w_body_apply_force_to_center(int64_t body_id, float fx, float fy, float fz, bool wake) {
  b3BodyId id = b3w_unpack_body(body_id);
  if (FERRITS_LIKELY(b3Body_IsValid(id))) {
    b3Body_ApplyForceToCenter(id, (b3Vec3){ fx, fy, fz }, wake);
  }
}

void b3w_body_apply_linear_impulse_to_center(int64_t body_id, float ix, float iy, float iz, bool wake) {
  b3BodyId id = b3w_unpack_body(body_id);
  if (FERRITS_LIKELY(b3Body_IsValid(id))) {
    b3Body_ApplyLinearImpulseToCenter(id, (b3Vec3){ ix, iy, iz }, wake);
  }
}

void b3w_body_apply_linear_impulse(int64_t body_id,
                                   float ix, float iy, float iz,
                                   float px, float py, float pz,
                                   bool wake) {
  b3BodyId id = b3w_unpack_body(body_id);
  if (FERRITS_LIKELY(b3Body_IsValid(id))) {
    b3Body_ApplyLinearImpulse(id, (b3Vec3){ ix, iy, iz }, (b3Pos){ px, py, pz }, wake);
  }
}

void b3w_body_apply_torque(int64_t body_id, float tx, float ty, float tz, bool wake) {
  b3BodyId id = b3w_unpack_body(body_id);
  if (FERRITS_LIKELY(b3Body_IsValid(id))) {
    b3Body_ApplyTorque(id, (b3Vec3){ tx, ty, tz }, wake);
  }
}

/* ------------------------------------------------------------------- Shapes */

int64_t b3w_shape_add_box(int64_t body_id,
                          float hx, float hy, float hz,
                          float density, float friction, float restitution,
                          bool is_sensor) {
  b3BodyId bid = b3w_require_body(body_id);
  b3ShapeDef def = b3w_make_shape_def(density, friction, restitution, is_sensor);
  b3BoxHull box = b3MakeBoxHull(hx, hy, hz);
  b3ShapeId sid = b3CreateHullShape(bid, &def, &box.base);
  return b3w_pack_shape(sid);
}

int64_t b3w_shape_add_sphere(int64_t body_id,
                             float cx, float cy, float cz, float radius,
                             float density, float friction, float restitution,
                             bool is_sensor) {
  b3BodyId bid = b3w_require_body(body_id);
  b3ShapeDef def = b3w_make_shape_def(density, friction, restitution, is_sensor);
  b3Sphere sphere = { .center = { cx, cy, cz }, .radius = radius };
  b3ShapeId sid = b3CreateSphereShape(bid, &def, &sphere);
  return b3w_pack_shape(sid);
}

int64_t b3w_shape_add_capsule(int64_t body_id,
                              float c1x, float c1y, float c1z,
                              float c2x, float c2y, float c2z,
                              float radius,
                              float density, float friction, float restitution,
                              bool is_sensor) {
  b3BodyId bid = b3w_require_body(body_id);
  b3ShapeDef def = b3w_make_shape_def(density, friction, restitution, is_sensor);
  b3Capsule capsule = {
    .center1 = { c1x, c1y, c1z },
    .center2 = { c2x, c2y, c2z },
    .radius = radius,
  };
  b3ShapeId sid = b3CreateCapsuleShape(bid, &def, &capsule);
  return b3w_pack_shape(sid);
}

int64_t b3w_shape_add_convex_hull(int64_t body_id,
                                  const float * restrict points_xyz, size_t points_xyz_len,
                                  int32_t max_vertices,
                                  float density, float friction, float restitution,
                                  bool is_sensor) {
  b3BodyId bid = b3w_require_body(body_id);
  size_t count = points_xyz_len / 3;
  if (FERRITS_UNLIKELY(count < 4 || points_xyz == NULL)) {
    ferrits_throw_range_error("box3d: convex hull requires at least 4 xyz points (12 floats)");
  }
  _Static_assert(sizeof(b3Vec3) == 3 * sizeof(float), "b3Vec3 layout");
  int max_v = max_vertices > 0 ? (int)max_vertices : B3_MAX_HULL_VERTICES;
  b3HullData *hull = b3CreateHull((const b3Vec3 *)points_xyz, (int)count, max_v);
  if (FERRITS_UNLIKELY(hull == NULL)) {
    ferrits_throw_error("box3d: degenerate convex hull point cloud");
  }
  b3ShapeDef def = b3w_make_shape_def(density, friction, restitution, is_sensor);
  b3ShapeId sid = b3CreateHullShape(bid, &def, hull);
  b3DestroyHull(hull);
  return b3w_pack_shape(sid);
}

void b3w_shape_destroy(int64_t shape_id, bool update_body_mass) {
  b3ShapeId sid = b3w_unpack_shape(shape_id);
  if (b3Shape_IsValid(sid)) {
    b3DestroyShape(sid, update_body_mass);
  }
}

/* ------------------------------------------------------------------- Joints */

int64_t b3w_joint_create_distance(ferrits_ext world,
                                  int64_t body_a, int64_t body_b,
                                  float ax, float ay, float az,
                                  float bx, float by, float bz,
                                  float length,
                                  bool enable_spring, float hertz, float damping_ratio,
                                  bool collide_connected) {
  b3w_world *w = b3w_require_world(world);
  b3DistanceJointDef def = b3DefaultDistanceJointDef();
  def.base.bodyIdA = b3w_require_body(body_a);
  def.base.bodyIdB = b3w_require_body(body_b);
  def.base.localFrameA.p = (b3Vec3){ ax, ay, az };
  def.base.localFrameB.p = (b3Vec3){ bx, by, bz };
  def.base.collideConnected = collide_connected;
  def.length = length;
  def.enableSpring = enable_spring;
  def.hertz = hertz;
  def.dampingRatio = damping_ratio;
  b3JointId jid = b3CreateDistanceJoint(w->id, &def);
  return b3w_pack_joint(jid);
}

int64_t b3w_joint_create_spherical(ferrits_ext world,
                                   int64_t body_a, int64_t body_b,
                                   float ax, float ay, float az,
                                   float bx, float by, float bz,
                                   bool enable_cone_limit, float cone_angle,
                                   bool collide_connected) {
  b3w_world *w = b3w_require_world(world);
  b3SphericalJointDef def = b3DefaultSphericalJointDef();
  def.base.bodyIdA = b3w_require_body(body_a);
  def.base.bodyIdB = b3w_require_body(body_b);
  def.base.localFrameA.p = (b3Vec3){ ax, ay, az };
  def.base.localFrameB.p = (b3Vec3){ bx, by, bz };
  def.base.collideConnected = collide_connected;
  def.enableConeLimit = enable_cone_limit;
  def.coneAngle = cone_angle;
  b3JointId jid = b3CreateSphericalJoint(w->id, &def);
  return b3w_pack_joint(jid);
}

void b3w_joint_destroy(int64_t joint_id, bool wake_attached) {
  b3JointId jid = b3w_unpack_joint(joint_id);
  if (b3Joint_IsValid(jid)) {
    b3DestroyJoint(jid, wake_attached);
  }
}

/* ------------------------------------------------------- Batched readbacks */

int32_t b3w_read_positions(const double * restrict body_ids, size_t body_ids_len,
                           float * restrict out_xyz, size_t out_xyz_len) {
  size_t count = body_ids_len;
  size_t cap = out_xyz_len / 3;
  if (count > cap) {
    count = cap;
  }
  if (count == 0 || body_ids == NULL || out_xyz == NULL) {
    return 0;
  }
  int32_t written = 0;
  for (size_t i = 0; i < count; ++i) {
    const b3BodySim *sim = b3w_lookup_body_sim((int64_t)body_ids[i]);
    if (FERRITS_UNLIKELY(sim == NULL)) {
      continue;
    }
    size_t base = (size_t)written * 3;
    out_xyz[base + 0] = (float)sim->transform.p.x;
    out_xyz[base + 1] = (float)sim->transform.p.y;
    out_xyz[base + 2] = (float)sim->transform.p.z;
    written++;
  }
  return written;
}

int32_t b3w_read_transforms(const double * restrict body_ids, size_t body_ids_len,
                            float * restrict out_pq, size_t out_pq_len) {
  size_t count = body_ids_len;
  size_t cap = out_pq_len / 7;
  if (count > cap) {
    count = cap;
  }
  if (count == 0 || body_ids == NULL || out_pq == NULL) {
    return 0;
  }
  int32_t written = 0;
  for (size_t i = 0; i < count; ++i) {
    const b3BodySim *sim = b3w_lookup_body_sim((int64_t)body_ids[i]);
    if (FERRITS_UNLIKELY(sim == NULL)) {
      continue;
    }
    size_t base = (size_t)written * 7;
    out_pq[base + 0] = (float)sim->transform.p.x;
    out_pq[base + 1] = (float)sim->transform.p.y;
    out_pq[base + 2] = (float)sim->transform.p.z;
    out_pq[base + 3] = sim->transform.q.v.x;
    out_pq[base + 4] = sim->transform.q.v.y;
    out_pq[base + 5] = sim->transform.q.v.z;
    out_pq[base + 6] = sim->transform.q.s;
    written++;
  }
  return written;
}
