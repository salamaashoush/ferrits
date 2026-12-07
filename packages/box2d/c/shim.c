/* shim.c — Zero-overhead C17 binding shim for `@tsllvm/box2d` (Box2D v3.3.0). */

#include "box2d_abi.h"

#include <box2d/box2d.h>
#include <stdatomic.h>
#include <stdio.h>

/* Declared in vendor/src/simd.c */
extern int b2GetSIMDWidth(void);

typedef struct {
  b2WorldId id;
  bool      destroyed;
} b2w_world;

static const tsllvm_type_tag B2W_WORLD_TAG = { "box2d.World" };
static _Atomic int32_t       b2w_live_worlds = 0;

static void b2w_world_finalize(void *ptr, void *hint) {
  (void)hint;
  b2w_world *w = (b2w_world *)ptr;
  if (w != NULL && !w->destroyed) {
    w->destroyed = true;
    if (b2World_IsValid(w->id)) {
      b2DestroyWorld(w->id);
    }
    atomic_fetch_sub(&b2w_live_worlds, 1);
  }
}

static b2w_world *b2w_require_world(tsllvm_ext handle) {
  b2w_world *w = (b2w_world *)tsllvm_ext_get(handle, &B2W_WORLD_TAG);
  if (TSLLVM_UNLIKELY(w == NULL || w->destroyed || !b2World_IsValid(w->id))) {
    tsllvm_throw_error("box2d: world has already been destroyed");
  }
  return w;
}

static b2BodyId b2w_require_body(uint64_t raw_id) {
  b2BodyId id = b2LoadBodyId(raw_id);
  if (TSLLVM_UNLIKELY(!b2Body_IsValid(id))) {
    tsllvm_throw_error("box2d: invalid or destroyed body handle");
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

tsllvm_str b2w_version(void) {
  b2Version v = b2GetVersion();
  char buf[48];
  int n = snprintf(buf, sizeof(buf), "%d.%d.%d", v.major, v.minor, v.revision);
  return tsllvm_str_new(buf, n > 0 ? (size_t)n : 0);
}

int32_t b2w_simd_width(void) {
  return (int32_t)b2GetSIMDWidth();
}

int32_t b2w_alive_worlds(void) {
  return atomic_load(&b2w_live_worlds);
}

/* ---------------------------------------------------------- World lifecycle */

tsllvm_ext b2w_world_create(float gx, float gy, int32_t worker_count) {
  b2WorldDef def = b2DefaultWorldDef();
  def.gravity = (b2Vec2){ gx, gy };
  if (worker_count > 0) {
    def.workerCount = worker_count;
  }

  void *storage = NULL;
  tsllvm_ext ext = tsllvm_ext_alloc(sizeof(b2w_world), &B2W_WORLD_TAG,
                                    b2w_world_finalize, NULL, &storage);
  b2w_world *w = (b2w_world *)storage;
  w->id = b2CreateWorld(&def);
  w->destroyed = false;
  atomic_fetch_add(&b2w_live_worlds, 1);
  return ext;
}

void b2w_world_destroy(tsllvm_ext world) {
  b2w_world *w = (b2w_world *)tsllvm_ext_get(world, &B2W_WORLD_TAG);
  if (w != NULL && !w->destroyed) {
    w->destroyed = true;
    if (b2World_IsValid(w->id)) {
      b2DestroyWorld(w->id);
    }
    atomic_fetch_sub(&b2w_live_worlds, 1);
  }
}

bool b2w_world_is_valid(tsllvm_ext world) {
  b2w_world *w = (b2w_world *)tsllvm_ext_get(world, &B2W_WORLD_TAG);
  return w != NULL && !w->destroyed && b2World_IsValid(w->id);
}

void b2w_world_step(tsllvm_ext world, float time_step, int32_t sub_step_count) {
  b2w_world *w = b2w_require_world(world);
  if (sub_step_count < 1) {
    sub_step_count = 1;
  }
  b2World_Step(w->id, time_step, sub_step_count);
}

void b2w_world_set_gravity(tsllvm_ext world, float gx, float gy) {
  b2w_world *w = b2w_require_world(world);
  b2World_SetGravity(w->id, (b2Vec2){ gx, gy });
}

void b2w_world_get_gravity(tsllvm_ext world, float *out_xy, size_t out_xy_len) {
  b2w_world *w = b2w_require_world(world);
  if (TSLLVM_UNLIKELY(out_xy_len < 2 || out_xy == NULL)) {
    tsllvm_throw_range_error("box2d: getGravity output slice requires length >= 2");
  }
  b2Vec2 g = b2World_GetGravity(w->id);
  out_xy[0] = g.x;
  out_xy[1] = g.y;
}

uint64_t b2w_world_cast_ray_closest(tsllvm_ext world,
                                    float ox, float oy,
                                    float tx, float ty,
                                    float *out5, size_t out5_len) {
  b2w_world *w = b2w_require_world(world);
  if (TSLLVM_UNLIKELY(out5_len < 5 || out5 == NULL)) {
    tsllvm_throw_range_error("box2d: castRayClosest output slice requires length >= 5");
  }
  b2QueryFilter filter = b2DefaultQueryFilter();
  b2RayResult res = b2World_CastRayClosest(
      w->id, (b2Pos){ ox, oy }, (b2Vec2){ tx, ty }, filter);
  if (!res.hit) {
    return 0;
  }
  out5[0] = (float)res.point.x;
  out5[1] = (float)res.point.y;
  out5[2] = res.normal.x;
  out5[3] = res.normal.y;
  out5[4] = res.fraction;
  b2BodyId hit_body = b2Shape_GetBody(res.shapeId);
  return b2StoreBodyId(hit_body);
}

/* ------------------------------------------------------------------- Bodies */

uint64_t b2w_body_create(tsllvm_ext world,
                         int32_t body_type,
                         float x, float y, float angle,
                         bool fixed_rotation,
                         float linear_damping,
                         float angular_damping,
                         float gravity_scale,
                         bool is_bullet) {
  b2w_world *w = b2w_require_world(world);
  if (TSLLVM_UNLIKELY(body_type < 0 || body_type >= b2_bodyTypeCount)) {
    tsllvm_throw_range_error("box2d: invalid BodyType");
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
  return b2StoreBodyId(id);
}

void b2w_body_destroy(uint64_t body_id) {
  b2BodyId id = b2LoadBodyId(body_id);
  if (b2Body_IsValid(id)) {
    b2DestroyBody(id);
  }
}

bool b2w_body_is_valid(uint64_t body_id) {
  return b2Body_IsValid(b2LoadBodyId(body_id));
}

bool b2w_body_is_awake(uint64_t body_id) {
  return b2Body_IsAwake(b2w_require_body(body_id));
}

void b2w_body_set_awake(uint64_t body_id, bool awake) {
  b2Body_SetAwake(b2w_require_body(body_id), awake);
}

float b2w_body_get_mass(uint64_t body_id) {
  return b2Body_GetMass(b2w_require_body(body_id));
}

float b2w_body_get_x(uint64_t body_id) {
  return (float)b2Body_GetPosition(b2w_require_body(body_id)).x;
}

float b2w_body_get_y(uint64_t body_id) {
  return (float)b2Body_GetPosition(b2w_require_body(body_id)).y;
}

float b2w_body_get_angle(uint64_t body_id) {
  return b2Rot_GetAngle(b2Body_GetRotation(b2w_require_body(body_id)));
}

void b2w_body_get_transform(uint64_t body_id, float *out3, size_t out3_len) {
  if (TSLLVM_UNLIKELY(out3_len < 3 || out3 == NULL)) {
    tsllvm_throw_range_error("box2d: getTransform output slice requires length >= 3");
  }
  b2WorldTransform xf = b2Body_GetTransform(b2w_require_body(body_id));
  out3[0] = (float)xf.p.x;
  out3[1] = (float)xf.p.y;
  out3[2] = b2Rot_GetAngle(xf.q);
}

void b2w_body_set_transform(uint64_t body_id, float x, float y, float angle) {
  b2Body_SetTransform(b2w_require_body(body_id), (b2Pos){ x, y }, b2MakeRot(angle));
}

void b2w_body_get_linear_velocity(uint64_t body_id, float *out2, size_t out2_len) {
  if (TSLLVM_UNLIKELY(out2_len < 2 || out2 == NULL)) {
    tsllvm_throw_range_error("box2d: getLinearVelocity output slice requires length >= 2");
  }
  b2Vec2 v = b2Body_GetLinearVelocity(b2w_require_body(body_id));
  out2[0] = v.x;
  out2[1] = v.y;
}

void b2w_body_set_linear_velocity(uint64_t body_id, float vx, float vy) {
  b2Body_SetLinearVelocity(b2w_require_body(body_id), (b2Vec2){ vx, vy });
}

float b2w_body_get_angular_velocity(uint64_t body_id) {
  return b2Body_GetAngularVelocity(b2w_require_body(body_id));
}

void b2w_body_set_angular_velocity(uint64_t body_id, float omega) {
  b2Body_SetAngularVelocity(b2w_require_body(body_id), omega);
}

void b2w_body_apply_force_to_center(uint64_t body_id, float fx, float fy, bool wake) {
  b2Body_ApplyForceToCenter(b2w_require_body(body_id), (b2Vec2){ fx, fy }, wake);
}

void b2w_body_apply_linear_impulse_to_center(uint64_t body_id, float ix, float iy, bool wake) {
  b2Body_ApplyLinearImpulseToCenter(b2w_require_body(body_id), (b2Vec2){ ix, iy }, wake);
}

void b2w_body_apply_linear_impulse(uint64_t body_id, float ix, float iy,
                                   float px, float py, bool wake) {
  b2Body_ApplyLinearImpulse(b2w_require_body(body_id),
                            (b2Vec2){ ix, iy }, (b2Pos){ px, py }, wake);
}

void b2w_body_apply_torque(uint64_t body_id, float torque, bool wake) {
  b2Body_ApplyTorque(b2w_require_body(body_id), torque, wake);
}

/* ------------------------------------------------------------------- Shapes */

uint64_t b2w_shape_add_box(uint64_t body_id,
                           float hx, float hy,
                           float density, float friction, float restitution,
                           bool is_sensor) {
  b2BodyId bid = b2w_require_body(body_id);
  b2ShapeDef def = b2w_make_shape_def(density, friction, restitution, is_sensor);
  b2Polygon poly = b2MakeBox(hx, hy);
  b2ShapeId sid = b2CreatePolygonShape(bid, &def, &poly);
  return b2StoreShapeId(sid);
}

uint64_t b2w_shape_add_circle(uint64_t body_id,
                              float cx, float cy, float radius,
                              float density, float friction, float restitution,
                              bool is_sensor) {
  b2BodyId bid = b2w_require_body(body_id);
  b2ShapeDef def = b2w_make_shape_def(density, friction, restitution, is_sensor);
  b2Circle circle = { .center = { cx, cy }, .radius = radius };
  b2ShapeId sid = b2CreateCircleShape(bid, &def, &circle);
  return b2StoreShapeId(sid);
}

uint64_t b2w_shape_add_capsule(uint64_t body_id,
                               float c1x, float c1y, float c2x, float c2y, float radius,
                               float density, float friction, float restitution,
                               bool is_sensor) {
  b2BodyId bid = b2w_require_body(body_id);
  b2ShapeDef def = b2w_make_shape_def(density, friction, restitution, is_sensor);
  b2Capsule capsule = { .center1 = { c1x, c1y }, .center2 = { c2x, c2y }, .radius = radius };
  b2ShapeId sid = b2CreateCapsuleShape(bid, &def, &capsule);
  return b2StoreShapeId(sid);
}

void b2w_shape_destroy(uint64_t shape_id, bool update_body_mass) {
  b2ShapeId sid = b2LoadShapeId(shape_id);
  if (b2Shape_IsValid(sid)) {
    b2DestroyShape(sid, update_body_mass);
  }
}

/* ------------------------------------------------------------------- Joints */

uint64_t b2w_joint_create_distance(tsllvm_ext world,
                                   uint64_t body_a, uint64_t body_b,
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
  return b2StoreJointId(jid);
}

uint64_t b2w_joint_create_revolute(tsllvm_ext world,
                                   uint64_t body_a, uint64_t body_b,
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
  return b2StoreJointId(jid);
}

void b2w_joint_destroy(uint64_t joint_id) {
  b2JointId jid = b2LoadJointId(joint_id);
  if (b2Joint_IsValid(jid)) {
    b2DestroyJoint(jid);
  }
}

/* ------------------------------------------------------- Batched transforms */

int32_t b2w_read_transforms(const uint64_t *body_ids, size_t body_ids_len,
                            float *out_xya, size_t out_xya_len) {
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
    b2BodyId id = b2LoadBodyId(body_ids[i]);
    if (!b2Body_IsValid(id)) {
      continue;
    }
    b2WorldTransform xf = b2Body_GetTransform(id);
    size_t base = (size_t)written * 3;
    out_xya[base + 0] = (float)xf.p.x;
    out_xya[base + 1] = (float)xf.p.y;
    out_xya[base + 2] = b2Rot_GetAngle(xf.q);
    written++;
  }
  return written;
}
