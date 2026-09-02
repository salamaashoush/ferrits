// Cameras, models and the third dimension.
//
// The pattern here is the same as everywhere else in this layer: the thing
// draws itself, and the `begin`/`end` pairs raylib needs are also available as
// a function that takes what goes between them, so an early `return` in the
// middle cannot leave the camera pushed.

import * as core from "./raw/core";
import * as models from "./raw/models";
import * as T from "./raw/types";
import { Color, Matrix, Rectangle, Vector2, Vector3, WHITE } from "./math";
import { Texture } from "./assets";

/// A 2D camera: pan, zoom and rotate a world that is bigger than the window.
export class Camera {
  readonly raw: T.Camera2D;

  constructor(raw = new T.Camera2D()) {
    this.raw = raw;
    if (this.raw.zoom === 0) this.raw.zoom = 1;
  }

  /// Looking at a world point, with that point in the middle of the window.
  static lookingAt(target: Vector2, screen: Vector2, zoom = 1): Camera {
    const c = new Camera();
    c.raw.target = target;
    c.raw.offset = screen.scale(0.5);
    c.raw.zoom = zoom;
    return c;
  }

  /// The world point the camera is centred on.
  get target(): Vector2 { return this.raw.target; }
  set target(v: Vector2) { this.raw.target = v; }
  /// Where in the window `target` appears. Half the window size centres it.
  get offset(): Vector2 { return this.raw.offset; }
  set offset(v: Vector2) { this.raw.offset = v; }
  get zoom(): number { return this.raw.zoom; }
  set zoom(v: number) { this.raw.zoom = v; }
  get rotation(): number { return this.raw.rotation; }
  set rotation(v: number) { this.raw.rotation = v; }

  /// Follow something, smoothly. `stiffness` is how much of the remaining
  /// distance is closed per second: 8 is snappy, 2 is languid. Frame-rate
  /// independent, which the naive `target += (goal - target) * 0.1` is not.
  follow(goal: Vector2, dt: number, stiffness = 6): this {
    const k = 1 - Math.exp(-stiffness * dt);
    this.raw.target = this.raw.target.add(goal.subtract(this.raw.target).scale(k));
    return this;
  }

  /// Where a world point lands on the screen, and back. What turns a mouse
  /// click into a place in the world.
  toScreen(world: Vector2): Vector2 { return core.getWorldToScreen2D(world, this.raw); }
  toWorld(screen: Vector2): Vector2 { return core.getScreenToWorld2D(screen, this.raw); }

  /// The part of the world the window is showing, which is what to cull
  /// against when there is more world than screen.
  visible(screen: Vector2): Rectangle {
    const topLeft = this.toWorld(new Vector2(0, 0));
    const bottomRight = this.toWorld(screen);
    return new Rectangle(topLeft.x, topLeft.y,
                         bottomRight.x - topLeft.x, bottomRight.y - topLeft.y);
  }

  begin(): void { core.beginMode2D(this.raw); }
  end(): void { core.endMode2D(); }
  /// Draw through it and finish.
  view(fn: () => void): void {
    core.beginMode2D(this.raw);
    fn();
    core.endMode2D();
  }
}

export const enum Projection {
  Perspective = 0,
  Orthographic = 1,
}

/// A 3D camera: where it is, what it is looking at, and how wide.
export class Camera3D {
  readonly raw: T.Camera3D;

  constructor(raw = new T.Camera3D()) {
    this.raw = raw;
    if (this.raw.up.lengthSqr === 0) this.raw.up = new Vector3(0, 1, 0);
    if (this.raw.fovy === 0) this.raw.fovy = 45;
  }

  static lookingAt(position: Vector3, target: Vector3, fovy = 45): Camera3D {
    const c = new Camera3D();
    c.raw.position = position;
    c.raw.target = target;
    c.raw.up = new Vector3(0, 1, 0);
    c.raw.fovy = fovy;
    c.raw.projection = Projection.Perspective;
    return c;
  }

  get position(): Vector3 { return this.raw.position; }
  set position(v: Vector3) { this.raw.position = v; }
  get target(): Vector3 { return this.raw.target; }
  set target(v: Vector3) { this.raw.target = v; }
  get up(): Vector3 { return this.raw.up; }
  set up(v: Vector3) { this.raw.up = v; }
  /// Vertical field of view in degrees for a perspective camera, or the height
  /// of the visible box for an orthographic one.
  get fov(): number { return this.raw.fovy; }
  set fov(v: number) { this.raw.fovy = v; }
  get projection(): number { return this.raw.projection; }
  set projection(v: number) { this.raw.projection = v; }

  /// Which way it is facing, as a unit vector.
  get forward(): Vector3 { return this.raw.target.subtract(this.raw.position).normalize(); }
  get right(): Vector3 { return this.forward.cross(this.raw.up).normalize(); }
  get distance(): number { return this.raw.position.distance(this.raw.target); }

  /// raylib's built-in movement. `CameraMode` in `tsllvm:gfx/raylib` names the
  /// modes: free, orbital, first person, third person.
  update(mode: number): this {
    core.updateCamera(this.raw, mode);
    return this;
  }
  /// The same, with the movement and rotation given rather than read from the
  /// input devices, which is what a game with its own control scheme wants.
  move(movement: Vector3, rotation: Vector3, zoom = 0): this {
    core.updateCameraPro(this.raw, movement, rotation, zoom);
    return this;
  }

  /// The ray under a screen point, which is how a click picks something in 3D.
  rayAt(screen: Vector2): T.Ray { return core.getScreenToWorldRay(screen, this.raw); }
  toScreen(world: Vector3): Vector2 { return core.getWorldToScreen(world, this.raw); }
  get matrix(): Matrix { return core.getCameraMatrix(this.raw); }

  begin(): void { core.beginMode3D(this.raw); }
  end(): void { core.endMode3D(); }
  view(fn: () => void): void {
    core.beginMode3D(this.raw);
    fn();
    core.endMode3D();
  }
}

export interface DrawModelOptions {
  scale?: number;
  tint?: Color;
  /// Turn about `axis` by this many degrees.
  rotation?: number;
  axis?: Vector3;
}

export class Model {
  readonly raw: T.Model;
  constructor(raw: T.Model) { this.raw = raw; }

  /// OBJ, glTF, GLB, IQM, VOX and M3D are all compiled in. Throws naming the
  /// call where it did not load.
  static load(path: string): Model { return new Model(models.loadModel(path)); }
  static fromMesh(m: Mesh): Model { return new Model(models.loadModelFromMesh(m.raw)); }

  get meshCount(): number { return models.getModelMeshCount(this.raw); }
  get materialCount(): number { return models.getModelMaterialCount(this.raw); }
  get transform(): Matrix { return models.getModelTransform(this.raw); }
  set transform(m: Matrix) { models.setModelTransform(this.raw, m); }
  get bounds(): T.BoundingBox { return models.getModelBoundingBox(this.raw); }
  mesh(index: number): Mesh { return new Mesh(models.getModelMeshesAt(this.raw, index)); }

  draw(at: Vector3, opts: DrawModelOptions = {}): void {
    const tint = opts.tint ?? WHITE;
    if (opts.rotation !== undefined) {
      models.drawModelEx(this.raw, at, opts.axis ?? new Vector3(0, 1, 0),
                         opts.rotation, new Vector3(1, 1, 1).scale(opts.scale ?? 1), tint);
      return;
    }
    models.drawModel(this.raw, at, opts.scale ?? 1, tint);
  }

  drawWires(at: Vector3, opts: DrawModelOptions = {}): void {
    models.drawModelWires(this.raw, at, opts.scale ?? 1, opts.tint ?? WHITE);
  }

  /// The texture a material map uses. `MaterialMapIndex` in `tsllvm:gfx/raylib`
  /// names the maps; `0` is the diffuse one, which is what "the texture" means
  /// for most models.
  setTexture(materialIndex: number, mapType: number, t: Texture): this {
    models.setMaterialTexture(
      models.getModelMaterialsAt(this.raw, materialIndex), mapType, t.raw);
    return this;
  }

  unload(): void { models.unloadModel(this.raw); }
}

export class Mesh {
  readonly raw: T.Mesh;
  constructor(raw: T.Mesh) { this.raw = raw; }

  static cube(width: number, height: number, length: number): Mesh {
    return new Mesh(models.genMeshCube(width, height, length));
  }
  static sphere(radius: number, rings = 16, slices = 16): Mesh {
    return new Mesh(models.genMeshSphere(radius, rings, slices));
  }
  static plane(width: number, length: number, resX = 1, resZ = 1): Mesh {
    return new Mesh(models.genMeshPlane(width, length, resX, resZ));
  }
  static cylinder(radius: number, height: number, slices = 16): Mesh {
    return new Mesh(models.genMeshCylinder(radius, height, slices));
  }
  static cone(radius: number, height: number, slices = 16): Mesh {
    return new Mesh(models.genMeshCone(radius, height, slices));
  }
  static torus(radius: number, size: number, radSeg = 16, sides = 16): Mesh {
    return new Mesh(models.genMeshTorus(radius, size, radSeg, sides));
  }
  static knot(radius: number, size: number, radSeg = 16, sides = 16): Mesh {
    return new Mesh(models.genMeshKnot(radius, size, radSeg, sides));
  }

  get vertexCount(): number { return models.getMeshVertexCount(this.raw); }
  get triangleCount(): number { return models.getMeshTriangleCount(this.raw); }
  get bounds(): T.BoundingBox { return models.getMeshBoundingBox(this.raw); }

  /// Normals from the geometry, which a mesh built by hand needs before it can
  /// be lit.
  computeTangents(): this { models.genMeshTangents(this.raw); return this; }
  toModel(): Model { return Model.fromMesh(this); }
  unload(): void { models.unloadMesh(this.raw); }
}

/// The 3D primitives, which are free functions in raylib and stay that way
/// here: they belong to no object.
class Draw3D {
  cube(at: Vector3, width: number, height: number, length: number, color: Color): void {
    models.drawCube(at, width, height, length, color);
  }
  cubeWires(at: Vector3, width: number, height: number, length: number, color: Color): void {
    models.drawCubeWires(at, width, height, length, color);
  }
  sphere(at: Vector3, radius: number, color: Color, rings = 16, slices = 16): void {
    models.drawSphereEx(at, radius, rings, slices, color);
  }
  sphereWires(at: Vector3, radius: number, color: Color, rings = 16, slices = 16): void {
    models.drawSphereWires(at, radius, rings, slices, color);
  }
  cylinder(at: Vector3, radiusTop: number, radiusBottom: number, height: number,
           slices: number, color: Color): void {
    models.drawCylinder(at, radiusTop, radiusBottom, height, slices, color);
  }
  capsule(from: Vector3, to: Vector3, radius: number, color: Color,
          slices = 16, rings = 8): void {
    models.drawCapsule(from, to, radius, slices, rings, color);
  }
  plane(at: Vector3, size: Vector2, color: Color): void {
    models.drawPlane(at, size, color);
  }
  line(from: Vector3, to: Vector3, color: Color): void {
    models.drawLine3D(from, to, color);
  }
  point(at: Vector3, color: Color): void { models.drawPoint3D(at, color); }
  triangle(a: Vector3, b: Vector3, c: Vector3, color: Color): void {
    models.drawTriangle3D(a, b, c, color);
  }
  /// The ground plane, which is the first thing to draw in any 3D scene
  /// because without it nothing has a position.
  grid(slices: number, spacing: number): void { models.drawGrid(slices, spacing); }
  ray(r: T.Ray, color: Color): void { models.drawRay(r, color); }
  box(b: T.BoundingBox, color: Color): void { models.drawBoundingBox(b, color); }
  /// A texture always facing the camera, which is how a tree, a particle and a
  /// health bar are drawn in a 3D world.
  billboard(camera: Camera3D, t: Texture, at: Vector3, size: number, tint = WHITE): void {
    models.drawBillboard(camera.raw, t.raw, at, size, tint);
  }
}

export const draw3d = new Draw3D();

/// Collision in three dimensions: what a click picks and what a bullet hits.
///
/// A `RayCollision` says whether it hit, how far along the ray, and the point
/// and normal there, which is everything a response needs.
class Collide3D {
  spheres(a: Vector3, ra: number, b: Vector3, rb: number): boolean {
    return models.checkCollisionSpheres(a, ra, b, rb);
  }
  boxes(a: T.BoundingBox, b: T.BoundingBox): boolean {
    return models.checkCollisionBoxes(a, b);
  }
  boxSphere(box: T.BoundingBox, at: Vector3, radius: number): boolean {
    return models.checkCollisionBoxSphere(box, at, radius);
  }
  raySphere(ray: T.Ray, at: Vector3, radius: number): T.RayCollision {
    return models.getRayCollisionSphere(ray, at, radius);
  }
  rayBox(ray: T.Ray, box: T.BoundingBox): T.RayCollision {
    return models.getRayCollisionBox(ray, box);
  }
  rayMesh(ray: T.Ray, mesh: Mesh, transform: Matrix): T.RayCollision {
    return models.getRayCollisionMesh(ray, mesh.raw, transform);
  }
  rayTriangle(ray: T.Ray, a: Vector3, b: Vector3, c: Vector3): T.RayCollision {
    return models.getRayCollisionTriangle(ray, a, b, c);
  }
  rayQuad(ray: T.Ray, a: Vector3, b: Vector3, c: Vector3, d: Vector3): T.RayCollision {
    return models.getRayCollisionQuad(ray, a, b, c, d);
  }
}

export const collide3d = new Collide3D();
