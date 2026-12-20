import type {
  bool,
  f32,
  f32_slice,
  f64_slice,
  i32,
  i53,
  Readonly,
  Throws,
  ts_ext,
  ts_str,
  u32,
} from "ferrits:native";

/* Diagnostics & version */
export declare function b3w_version(): Readonly<ts_str>;
export declare function b3w_simd_width(): Readonly<i32>;
export declare function b3w_alive_worlds(): Readonly<i32>;

/* World lifecycle & stepping */
export declare function b3w_world_create(gx: f32, gy: f32, gz: f32, worker_count: i32): ts_ext;
export declare function b3w_world_get_id(world: ts_ext): Readonly<u32>;
export declare function b3w_world_destroy(world: ts_ext): void;
export declare function b3w_world_is_valid(world: ts_ext): Readonly<bool>;
export declare function b3w_world_step(world: ts_ext, time_step: f32, sub_step_count: i32): Throws<void>;
export declare function b3w_world_set_gravity(world: ts_ext, gx: f32, gy: f32, gz: f32): Throws<void>;
export declare function b3w_world_get_gravity(world: ts_ext, out_xyz: f32_slice): Throws<void>;
export declare function b3w_world_cast_ray_closest(
  world_id: u32,
  ox: f32,
  oy: f32,
  oz: f32,
  tx: f32,
  ty: f32,
  tz: f32,
  out7: f32_slice,
): i53;

/* Bodies (unboxed i53 handles; nounwind fast-path getters for FatLTO inlining) */
export declare function b3w_body_create(
  world: ts_ext,
  body_type: i32,
  x: f32,
  y: f32,
  z: f32,
  qx: f32,
  qy: f32,
  qz: f32,
  qw: f32,
  fixed_rotation: bool,
  linear_damping: f32,
  angular_damping: f32,
  gravity_scale: f32,
  is_bullet: bool,
): Throws<i53>;
export declare function b3w_body_destroy(body_id: i53): void;
export declare function b3w_body_is_valid(body_id: i53): Readonly<bool>;
export declare function b3w_body_is_awake(body_id: i53): Readonly<bool>;
export declare function b3w_body_set_awake(body_id: i53, awake: bool): void;
export declare function b3w_body_get_mass(body_id: i53): Readonly<f32>;
export declare function b3w_body_get_x(body_id: i53): Readonly<f32>;
export declare function b3w_body_get_y(body_id: i53): Readonly<f32>;
export declare function b3w_body_get_z(body_id: i53): Readonly<f32>;
export declare function b3w_body_get_position(body_id: i53, out3: f32_slice): void;
export declare function b3w_body_get_transform(body_id: i53, out7: f32_slice): void;
export declare function b3w_body_set_transform(
  body_id: i53,
  x: f32,
  y: f32,
  z: f32,
  qx: f32,
  qy: f32,
  qz: f32,
  qw: f32,
): void;
export declare function b3w_body_get_linear_velocity(body_id: i53, out3: f32_slice): void;
export declare function b3w_body_set_linear_velocity(body_id: i53, vx: f32, vy: f32, vz: f32): void;
export declare function b3w_body_get_angular_velocity(body_id: i53, out3: f32_slice): void;
export declare function b3w_body_set_angular_velocity(body_id: i53, wx: f32, wy: f32, wz: f32): void;
export declare function b3w_body_apply_force_to_center(
  body_id: i53,
  fx: f32,
  fy: f32,
  fz: f32,
  wake: bool,
): void;
export declare function b3w_body_apply_linear_impulse_to_center(
  body_id: i53,
  ix: f32,
  iy: f32,
  iz: f32,
  wake: bool,
): void;
export declare function b3w_body_apply_linear_impulse(
  body_id: i53,
  ix: f32,
  iy: f32,
  iz: f32,
  px: f32,
  py: f32,
  pz: f32,
  wake: bool,
): void;
export declare function b3w_body_apply_torque(
  body_id: i53,
  tx: f32,
  ty: f32,
  tz: f32,
  wake: bool,
): void;

/* Shapes */
export declare function b3w_shape_add_box(
  body_id: i53,
  hx: f32,
  hy: f32,
  hz: f32,
  density: f32,
  friction: f32,
  restitution: f32,
  is_sensor: bool,
): Throws<i53>;
export declare function b3w_shape_add_sphere(
  body_id: i53,
  cx: f32,
  cy: f32,
  cz: f32,
  radius: f32,
  density: f32,
  friction: f32,
  restitution: f32,
  is_sensor: bool,
): Throws<i53>;
export declare function b3w_shape_add_capsule(
  body_id: i53,
  c1x: f32,
  c1y: f32,
  c1z: f32,
  c2x: f32,
  c2y: f32,
  c2z: f32,
  radius: f32,
  density: f32,
  friction: f32,
  restitution: f32,
  is_sensor: bool,
): Throws<i53>;
export declare function b3w_shape_add_convex_hull(
  body_id: i53,
  points_xyz: f32_slice,
  max_vertices: i32,
  density: f32,
  friction: f32,
  restitution: f32,
  is_sensor: bool,
): Throws<i53>;
export declare function b3w_shape_destroy(shape_id: i53, update_body_mass: bool): void;

/* Joints */
export declare function b3w_joint_create_distance(
  world: ts_ext,
  body_a: i53,
  body_b: i53,
  ax: f32,
  ay: f32,
  az: f32,
  bx: f32,
  by: f32,
  bz: f32,
  length: f32,
  enable_spring: bool,
  hertz: f32,
  damping_ratio: f32,
  collide_connected: bool,
): Throws<i53>;
export declare function b3w_joint_create_spherical(
  world: ts_ext,
  body_a: i53,
  body_b: i53,
  ax: f32,
  ay: f32,
  az: f32,
  bx: f32,
  by: f32,
  bz: f32,
  enable_cone_limit: bool,
  cone_angle: f32,
  collide_connected: bool,
): Throws<i53>;
export declare function b3w_joint_destroy(joint_id: i53, wake_attached: bool): void;

/* Zero-copy batched readbacks */
export declare function b3w_read_positions(body_ids: f64_slice, out_xyz: f32_slice): i32;
export declare function b3w_read_transforms(body_ids: f64_slice, out_pq: f32_slice): i32;
