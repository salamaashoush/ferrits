import type { NativeHandle } from "ferrits:native";
import * as raw from "./raw.d.ts";

export const BodyType = {
  Static: 0,
  Kinematic: 1,
  Dynamic: 2,
} as const;

export type BodyTypeValue = 0 | 1 | 2;

export interface Vec3 {
  x: number;
  y: number;
  z: number;
}

export interface Quat {
  x: number;
  y: number;
  z: number;
  w: number;
}

export interface Transform3D {
  position: Vec3;
  rotation: Quat;
}

export interface World3DOptions {
  gravity?: Vec3;
  workerCount?: number;
}

export interface Body3DOptions {
  type?: BodyTypeValue;
  position?: Vec3;
  rotation?: Quat;
  fixedRotation?: boolean;
  linearDamping?: number;
  angularDamping?: number;
  gravityScale?: number;
  isBullet?: boolean;
}

export interface Shape3DOptions {
  density?: number;
  friction?: number;
  restitution?: number;
  isSensor?: boolean;
}

export interface DistanceJoint3DOptions {
  anchorA?: Vec3;
  anchorB?: Vec3;
  length: number;
  enableSpring?: boolean;
  hertz?: number;
  dampingRatio?: number;
  collideConnected?: boolean;
}

export interface SphericalJoint3DOptions {
  anchorA?: Vec3;
  anchorB?: Vec3;
  enableConeLimit?: boolean;
  coneAngle?: number;
  collideConnected?: boolean;
}

export interface RaycastHit3D {
  readonly bodyId: number;
  readonly point: Vec3;
  readonly normal: Vec3;
  readonly fraction: number;
}

export function version(): string {
  return raw.b3w_version();
}

export function simdWidth(): number {
  return raw.b3w_simd_width();
}

export function aliveWorlds(): number {
  return raw.b3w_alive_worlds();
}

export function readPositions(bodyIds: Float64Array, outXyz: Float32Array): number {
  return raw.b3w_read_positions(bodyIds, outXyz);
}

export function readTransforms(bodyIds: Float64Array, outPosQuat: Float32Array): number {
  return raw.b3w_read_transforms(bodyIds, outPosQuat);
}

export function bodyX(bodyId: number): number {
  return raw.b3w_body_get_x(bodyId);
}

export function bodyY(bodyId: number): number {
  return raw.b3w_body_get_y(bodyId);
}

export function bodyZ(bodyId: number): number {
  return raw.b3w_body_get_z(bodyId);
}

export function bodyPositionInto(bodyId: number, outXyz: Float32Array): void {
  raw.b3w_body_get_position(bodyId, outXyz);
}

const scratch3 = new Float32Array(3);
const scratch7 = new Float32Array(7);

export class Body3D {
  readonly id: number;
  private readonly _world: NativeHandle;

  constructor(id: number, worldHandle: NativeHandle) {
    this.id = id;
    this._world = worldHandle;
  }

  get isValid(): boolean {
    return raw.b3w_body_is_valid(this.id);
  }

  get isAwake(): boolean {
    return raw.b3w_body_is_awake(this.id);
  }

  setAwake(awake: boolean): void {
    raw.b3w_body_set_awake(this.id, awake);
  }

  get mass(): number {
    return raw.b3w_body_get_mass(this.id);
  }

  get x(): number {
    return raw.b3w_body_get_x(this.id);
  }

  get y(): number {
    return raw.b3w_body_get_y(this.id);
  }

  get z(): number {
    return raw.b3w_body_get_z(this.id);
  }

  getPosition(): Vec3 {
    raw.b3w_body_get_position(this.id, scratch3);
    return { x: scratch3[0]!, y: scratch3[1]!, z: scratch3[2]! };
  }

  getPositionInto(outXyz: Float32Array): void {
    raw.b3w_body_get_position(this.id, outXyz);
  }

  getTransform(): Transform3D {
    raw.b3w_body_get_transform(this.id, scratch7);
    return {
      position: { x: scratch7[0]!, y: scratch7[1]!, z: scratch7[2]! },
      rotation: { x: scratch7[3]!, y: scratch7[4]!, z: scratch7[5]!, w: scratch7[6]! },
    };
  }

  getTransformInto(outPosQuat7: Float32Array): void {
    raw.b3w_body_get_transform(this.id, outPosQuat7);
  }

  setTransform(pos: Vec3, rot?: Quat): void {
    raw.b3w_body_set_transform(
      this.id,
      pos.x,
      pos.y,
      pos.z,
      rot?.x ?? 0,
      rot?.y ?? 0,
      rot?.z ?? 0,
      rot?.w ?? 1,
    );
  }

  getLinearVelocity(): Vec3 {
    raw.b3w_body_get_linear_velocity(this.id, scratch3);
    return { x: scratch3[0]!, y: scratch3[1]!, z: scratch3[2]! };
  }

  getLinearVelocityInto(outVxyz: Float32Array): void {
    raw.b3w_body_get_linear_velocity(this.id, outVxyz);
  }

  setLinearVelocity(vx: number, vy: number, vz: number): void {
    raw.b3w_body_set_linear_velocity(this.id, vx, vy, vz);
  }

  getAngularVelocity(): Vec3 {
    raw.b3w_body_get_angular_velocity(this.id, scratch3);
    return { x: scratch3[0]!, y: scratch3[1]!, z: scratch3[2]! };
  }

  getAngularVelocityInto(outWxyz: Float32Array): void {
    raw.b3w_body_get_angular_velocity(this.id, outWxyz);
  }

  setAngularVelocity(wx: number, wy: number, wz: number): void {
    raw.b3w_body_set_angular_velocity(this.id, wx, wy, wz);
  }

  applyForceToCenter(fx: number, fy: number, fz: number, wake = true): void {
    raw.b3w_body_apply_force_to_center(this.id, fx, fy, fz, wake);
  }

  applyLinearImpulseToCenter(ix: number, iy: number, iz: number, wake = true): void {
    raw.b3w_body_apply_linear_impulse_to_center(this.id, ix, iy, iz, wake);
  }

  applyLinearImpulse(
    ix: number,
    iy: number,
    iz: number,
    px: number,
    py: number,
    pz: number,
    wake = true,
  ): void {
    raw.b3w_body_apply_linear_impulse(this.id, ix, iy, iz, px, py, pz, wake);
  }

  applyTorque(tx: number, ty: number, tz: number, wake = true): void {
    raw.b3w_body_apply_torque(this.id, tx, ty, tz, wake);
  }

  addBox(hx: number, hy: number, hz: number, opts?: Shape3DOptions): number {
    return raw.b3w_shape_add_box(
      this.id,
      hx,
      hy,
      hz,
      opts?.density ?? 1.0,
      opts?.friction ?? 0.6,
      opts?.restitution ?? 0.0,
      opts?.isSensor ?? false,
    );
  }

  addSphere(radius: number, cx = 0, cy = 0, cz = 0, opts?: Shape3DOptions): number {
    return raw.b3w_shape_add_sphere(
      this.id,
      cx,
      cy,
      cz,
      radius,
      opts?.density ?? 1.0,
      opts?.friction ?? 0.6,
      opts?.restitution ?? 0.0,
      opts?.isSensor ?? false,
    );
  }

  addCapsule(
    c1: Vec3,
    c2: Vec3,
    radius: number,
    opts?: Shape3DOptions,
  ): number {
    return raw.b3w_shape_add_capsule(
      this.id,
      c1.x,
      c1.y,
      c1.z,
      c2.x,
      c2.y,
      c2.z,
      radius,
      opts?.density ?? 1.0,
      opts?.friction ?? 0.6,
      opts?.restitution ?? 0.0,
      opts?.isSensor ?? false,
    );
  }

  addConvexHull(pointsXyz: Float32Array, maxVertices = 0, opts?: Shape3DOptions): number {
    return raw.b3w_shape_add_convex_hull(
      this.id,
      pointsXyz,
      maxVertices,
      opts?.density ?? 1.0,
      opts?.friction ?? 0.6,
      opts?.restitution ?? 0.0,
      opts?.isSensor ?? false,
    );
  }

  destroy(): void {
    raw.b3w_body_destroy(this.id);
  }
}

export class World3D {
  readonly handle: NativeHandle;
  readonly worldId: number;

  constructor(opts?: World3DOptions) {
    const gx = opts?.gravity?.x ?? 0.0;
    const gy = opts?.gravity?.y ?? -9.81;
    const gz = opts?.gravity?.z ?? 0.0;
    const workers = opts?.workerCount ?? 1;
    this.handle = raw.b3w_world_create(gx, gy, gz, workers);
    this.worldId = raw.b3w_world_get_id(this.handle);
  }

  get isValid(): boolean {
    return raw.b3w_world_is_valid(this.handle);
  }

  destroy(): void {
    raw.b3w_world_destroy(this.handle);
  }

  step(timeStep = 1 / 60, subStepCount = 4): void {
    raw.b3w_world_step(this.handle, timeStep, subStepCount);
  }

  setGravity(gx: number, gy: number, gz: number): void {
    raw.b3w_world_set_gravity(this.handle, gx, gy, gz);
  }

  getGravity(): Vec3 {
    raw.b3w_world_get_gravity(this.handle, scratch3);
    return { x: scratch3[0]!, y: scratch3[1]!, z: scratch3[2]! };
  }

  createBody(opts?: Body3DOptions): Body3D {
    const id = raw.b3w_body_create(
      this.handle,
      opts?.type ?? BodyType.Dynamic,
      opts?.position?.x ?? 0,
      opts?.position?.y ?? 0,
      opts?.position?.z ?? 0,
      opts?.rotation?.x ?? 0,
      opts?.rotation?.y ?? 0,
      opts?.rotation?.z ?? 0,
      opts?.rotation?.w ?? 1,
      opts?.fixedRotation ?? false,
      opts?.linearDamping ?? 0,
      opts?.angularDamping ?? 0,
      opts?.gravityScale ?? 1,
      opts?.isBullet ?? false,
    );
    return new Body3D(id, this.handle);
  }

  createDistanceJoint(bodyA: Body3D, bodyB: Body3D, opts: DistanceJoint3DOptions): number {
    return raw.b3w_joint_create_distance(
      this.handle,
      bodyA.id,
      bodyB.id,
      opts.anchorA?.x ?? 0,
      opts.anchorA?.y ?? 0,
      opts.anchorA?.z ?? 0,
      opts.anchorB?.x ?? 0,
      opts.anchorB?.y ?? 0,
      opts.anchorB?.z ?? 0,
      opts.length,
      opts.enableSpring ?? false,
      opts.hertz ?? 0,
      opts.dampingRatio ?? 0,
      opts.collideConnected ?? false,
    );
  }

  createSphericalJoint(bodyA: Body3D, bodyB: Body3D, opts?: SphericalJoint3DOptions): number {
    return raw.b3w_joint_create_spherical(
      this.handle,
      bodyA.id,
      bodyB.id,
      opts?.anchorA?.x ?? 0,
      opts?.anchorA?.y ?? 0,
      opts?.anchorA?.z ?? 0,
      opts?.anchorB?.x ?? 0,
      opts?.anchorB?.y ?? 0,
      opts?.anchorB?.z ?? 0,
      opts?.enableConeLimit ?? false,
      opts?.coneAngle ?? 0,
      opts?.collideConnected ?? false,
    );
  }

  destroyJoint(jointId: number, wakeAttached = true): void {
    raw.b3w_joint_destroy(jointId, wakeAttached);
  }

  /** Zero-allocation 3D raycast: returns hit body id (0 on miss) and writes [px, py, pz, nx, ny, nz, fraction] into `out7`. */
  castRayClosestInto(
    ox: number,
    oy: number,
    oz: number,
    tx: number,
    ty: number,
    tz: number,
    out7: Float32Array,
  ): number {
    return raw.b3w_world_cast_ray_closest(this.worldId, ox, oy, oz, tx, ty, tz, out7);
  }

  castRayClosest(origin: Vec3, translation: Vec3): RaycastHit3D | null {
    const bodyId = raw.b3w_world_cast_ray_closest(
      this.worldId,
      origin.x,
      origin.y,
      origin.z,
      translation.x,
      translation.y,
      translation.z,
      scratch7,
    );
    if (bodyId === 0) {
      return null;
    }
    return {
      bodyId,
      point: { x: scratch7[0]!, y: scratch7[1]!, z: scratch7[2]! },
      normal: { x: scratch7[3]!, y: scratch7[4]!, z: scratch7[5]! },
      fraction: scratch7[6]!,
    };
  }

  readPositions(bodyIds: Float64Array, outXyz: Float32Array): number {
    return raw.b3w_read_positions(bodyIds, outXyz);
  }

  readTransforms(bodyIds: Float64Array, outPosQuat: Float32Array): number {
    return raw.b3w_read_transforms(bodyIds, outPosQuat);
  }
}
