import type { NativeHandle } from "ferrits:native";
import * as raw from "./raw.d.ts";

export const BodyType = {
  Static: 0,
  Kinematic: 1,
  Dynamic: 2,
} as const;

export type BodyTypeValue = 0 | 1 | 2;

export interface Vec2 {
  x: number;
  y: number;
}

export interface Transform2D {
  x: number;
  y: number;
  angle: number;
}

export interface WorldOptions {
  gravity?: Vec2;
  workerCount?: number;
}

export interface BodyOptions {
  type?: BodyTypeValue;
  x?: number;
  y?: number;
  angle?: number;
  fixedRotation?: boolean;
  linearDamping?: number;
  angularDamping?: number;
  gravityScale?: number;
  isBullet?: boolean;
}

export interface ShapeOptions {
  density?: number;
  friction?: number;
  restitution?: number;
  isSensor?: boolean;
}

export interface DistanceJointOptions {
  anchorA?: Vec2;
  anchorB?: Vec2;
  length: number;
  enableSpring?: boolean;
  hertz?: number;
  dampingRatio?: number;
  collideConnected?: boolean;
}

export interface RevoluteJointOptions {
  anchorA?: Vec2;
  anchorB?: Vec2;
  enableLimit?: boolean;
  lowerAngle?: number;
  upperAngle?: number;
  enableMotor?: boolean;
  maxMotorTorque?: number;
  motorSpeed?: number;
  collideConnected?: boolean;
}

export interface RaycastHit2D {
  readonly bodyId: number;
  readonly point: Vec2;
  readonly normal: Vec2;
  readonly fraction: number;
}

export function version(): string {
  return raw.b2w_version();
}

export function simdWidth(): number {
  return raw.b2w_simd_width();
}

export function aliveWorlds(): number {
  return raw.b2w_alive_worlds();
}

export function readPositions(bodyIds: Float64Array, outXy: Float32Array): number {
  return raw.b2w_read_positions(bodyIds, outXy);
}

export function readTransforms(bodyIds: Float64Array, outXya: Float32Array): number {
  return raw.b2w_read_transforms(bodyIds, outXya);
}

export function bodyX(bodyId: number): number {
  return raw.b2w_body_get_x(bodyId);
}

export function bodyY(bodyId: number): number {
  return raw.b2w_body_get_y(bodyId);
}

export function bodyPositionInto(bodyId: number, outXy: Float32Array): void {
  raw.b2w_body_get_position(bodyId, outXy);
}

const scratch2 = new Float32Array(2);
const scratch3 = new Float32Array(3);
const scratch5 = new Float32Array(5);

export class Body {
  readonly id: number;
  private readonly _world: NativeHandle;

  constructor(id: number, worldHandle: NativeHandle) {
    this.id = id;
    this._world = worldHandle;
  }

  get isValid(): boolean {
    return raw.b2w_body_is_valid(this.id);
  }

  get isAwake(): boolean {
    return raw.b2w_body_is_awake(this.id);
  }

  setAwake(awake: boolean): void {
    raw.b2w_body_set_awake(this.id, awake);
  }

  get mass(): number {
    return raw.b2w_body_get_mass(this.id);
  }

  get x(): number {
    return raw.b2w_body_get_x(this.id);
  }

  get y(): number {
    return raw.b2w_body_get_y(this.id);
  }

  get angle(): number {
    return raw.b2w_body_get_angle(this.id);
  }

  getPosition(): Vec2 {
    raw.b2w_body_get_position(this.id, scratch2);
    return { x: scratch2[0]!, y: scratch2[1]! };
  }

  getPositionInto(outXy: Float32Array): void {
    raw.b2w_body_get_position(this.id, outXy);
  }

  getTransform(): Transform2D {
    raw.b2w_body_get_transform(this.id, scratch3);
    return { x: scratch3[0]!, y: scratch3[1]!, angle: scratch3[2]! };
  }

  getTransformInto(outXya: Float32Array): void {
    raw.b2w_body_get_transform(this.id, outXya);
  }

  setTransform(x: number, y: number, angle = 0): void {
    raw.b2w_body_set_transform(this.id, x, y, angle);
  }

  getLinearVelocity(): Vec2 {
    raw.b2w_body_get_linear_velocity(this.id, scratch2);
    return { x: scratch2[0]!, y: scratch2[1]! };
  }

  getLinearVelocityInto(outVxVy: Float32Array): void {
    raw.b2w_body_get_linear_velocity(this.id, outVxVy);
  }

  setLinearVelocity(vx: number, vy: number): void {
    raw.b2w_body_set_linear_velocity(this.id, vx, vy);
  }

  get angularVelocity(): number {
    return raw.b2w_body_get_angular_velocity(this.id);
  }

  set angularVelocity(omega: number) {
    raw.b2w_body_set_angular_velocity(this.id, omega);
  }

  applyForceToCenter(fx: number, fy: number, wake = true): void {
    raw.b2w_body_apply_force_to_center(this.id, fx, fy, wake);
  }

  applyLinearImpulseToCenter(ix: number, iy: number, wake = true): void {
    raw.b2w_body_apply_linear_impulse_to_center(this.id, ix, iy, wake);
  }

  applyLinearImpulse(ix: number, iy: number, px: number, py: number, wake = true): void {
    raw.b2w_body_apply_linear_impulse(this.id, ix, iy, px, py, wake);
  }

  applyTorque(torque: number, wake = true): void {
    raw.b2w_body_apply_torque(this.id, torque, wake);
  }

  addBox(halfWidth: number, halfHeight: number, opts?: ShapeOptions): number {
    return raw.b2w_shape_add_box(
      this.id,
      halfWidth,
      halfHeight,
      opts?.density ?? 1.0,
      opts?.friction ?? 0.6,
      opts?.restitution ?? 0.0,
      opts?.isSensor ?? false,
    );
  }

  addCircle(radius: number, cx = 0, cy = 0, opts?: ShapeOptions): number {
    return raw.b2w_shape_add_circle(
      this.id,
      cx,
      cy,
      radius,
      opts?.density ?? 1.0,
      opts?.friction ?? 0.6,
      opts?.restitution ?? 0.0,
      opts?.isSensor ?? false,
    );
  }

  addCapsule(
    c1x: number,
    c1y: number,
    c2x: number,
    c2y: number,
    radius: number,
    opts?: ShapeOptions,
  ): number {
    return raw.b2w_shape_add_capsule(
      this.id,
      c1x,
      c1y,
      c2x,
      c2y,
      radius,
      opts?.density ?? 1.0,
      opts?.friction ?? 0.6,
      opts?.restitution ?? 0.0,
      opts?.isSensor ?? false,
    );
  }

  destroy(): void {
    raw.b2w_body_destroy(this.id);
  }
}

export class World {
  readonly handle: NativeHandle;
  readonly worldId: number;

  constructor(opts?: WorldOptions) {
    const gx = opts?.gravity?.x ?? 0.0;
    const gy = opts?.gravity?.y ?? -9.81;
    const workers = opts?.workerCount ?? 1;
    this.handle = raw.b2w_world_create(gx, gy, workers);
    this.worldId = raw.b2w_world_get_id(this.handle);
  }

  get isValid(): boolean {
    return raw.b2w_world_is_valid(this.handle);
  }

  destroy(): void {
    raw.b2w_world_destroy(this.handle);
  }

  step(timeStep = 1 / 60, subStepCount = 4): void {
    raw.b2w_world_step(this.handle, timeStep, subStepCount);
  }

  setGravity(gx: number, gy: number): void {
    raw.b2w_world_set_gravity(this.handle, gx, gy);
  }

  getGravity(): Vec2 {
    raw.b2w_world_get_gravity(this.handle, scratch2);
    return { x: scratch2[0]!, y: scratch2[1]! };
  }

  createBody(opts?: BodyOptions): Body {
    const id = raw.b2w_body_create(
      this.handle,
      opts?.type ?? BodyType.Dynamic,
      opts?.x ?? 0,
      opts?.y ?? 0,
      opts?.angle ?? 0,
      opts?.fixedRotation ?? false,
      opts?.linearDamping ?? 0,
      opts?.angularDamping ?? 0,
      opts?.gravityScale ?? 1,
      opts?.isBullet ?? false,
    );
    return new Body(id, this.handle);
  }

  createDistanceJoint(bodyA: Body, bodyB: Body, opts: DistanceJointOptions): number {
    return raw.b2w_joint_create_distance(
      this.handle,
      bodyA.id,
      bodyB.id,
      opts.anchorA?.x ?? 0,
      opts.anchorA?.y ?? 0,
      opts.anchorB?.x ?? 0,
      opts.anchorB?.y ?? 0,
      opts.length,
      opts.enableSpring ?? false,
      opts.hertz ?? 0,
      opts.dampingRatio ?? 0,
      opts.collideConnected ?? false,
    );
  }

  createRevoluteJoint(bodyA: Body, bodyB: Body, opts?: RevoluteJointOptions): number {
    return raw.b2w_joint_create_revolute(
      this.handle,
      bodyA.id,
      bodyB.id,
      opts?.anchorA?.x ?? 0,
      opts?.anchorA?.y ?? 0,
      opts?.anchorB?.x ?? 0,
      opts?.anchorB?.y ?? 0,
      opts?.enableLimit ?? false,
      opts?.lowerAngle ?? 0,
      opts?.upperAngle ?? 0,
      opts?.enableMotor ?? false,
      opts?.maxMotorTorque ?? 0,
      opts?.motorSpeed ?? 0,
      opts?.collideConnected ?? false,
    );
  }

  destroyJoint(jointId: number): void {
    raw.b2w_joint_destroy(jointId);
  }

  /** Zero-allocation raycast: returns hit body id (0 on miss) and writes [px, py, nx, ny, fraction] into `out5`. */
  castRayClosestInto(
    ox: number,
    oy: number,
    tx: number,
    ty: number,
    out5: Float32Array,
  ): number {
    return raw.b2w_world_cast_ray_closest(this.worldId, ox, oy, tx, ty, out5);
  }

  castRayClosest(origin: Vec2, translation: Vec2): RaycastHit2D | null {
    const bodyId = raw.b2w_world_cast_ray_closest(
      this.worldId,
      origin.x,
      origin.y,
      translation.x,
      translation.y,
      scratch5,
    );
    if (bodyId === 0) {
      return null;
    }
    return {
      bodyId,
      point: { x: scratch5[0]!, y: scratch5[1]! },
      normal: { x: scratch5[2]!, y: scratch5[3]! },
      fraction: scratch5[4]!,
    };
  }

  readPositions(bodyIds: Float64Array, outXy: Float32Array): number {
    return raw.b2w_read_positions(bodyIds, outXy);
  }

  readTransforms(bodyIds: Float64Array, outXya: Float32Array): number {
    return raw.b2w_read_transforms(bodyIds, outXya);
  }
}
