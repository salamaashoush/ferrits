// Cameras, models and the third dimension.
//
// The pattern here is the same as everywhere else in this layer: the thing
// draws itself, and the `begin`/`end` pairs raylib needs are also available as
// a function that takes what goes between them, so an early `return` in the
// middle cannot leave the camera pushed.

import * as core from "./raw/core";
import * as models from "./raw/models";
import * as T from "./raw/types";
import { Matrix, Rectangle, Vector2, Vector3 } from "@ferrits/math/linear";
import { Color, WHITE } from "@ferrits/math/colors";
import { Image, Shader, Texture } from "./assets";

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

  /// raylib's built-in movement. `CameraMode` in `ferrits:raylib/raylib` names the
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

/// Two eyes rather than one: the scene drawn twice into half the window each,
/// with the lens distortion a headset needs applied on the way out.
///
/// It needs no headset to run. raylib's stereo mode is a pair of projections
/// and a barrel distortion, so what it produces on an ordinary display is the
/// side-by-side image a phone-in-a-holder viewer wants, and that is also what
/// makes it checkable: the left half and the right half differ by the eye
/// separation and by nothing else.
///
///     const vr = VrStereo.forDevice(VrStereo.hmd());
///     const distort = Shader.load("distortion.vs", "distortion.fs");
///     canvas.render(() => vr.render(() => camera.view(() => scene())));
///     distort.use(() => canvas.draw(screen));
///
/// The distortion shader is the program's: raylib ships one with its examples
/// and this layer does not carry a copy, because a lens profile belongs to a
/// headset and not to a binding. Without one the two halves are undistorted,
/// which is correct for a viewer with no lenses in it.
export class VrStereo {
  readonly raw: T.VrStereoConfig;
  constructor(raw: T.VrStereoConfig) { this.raw = raw; }

  /// The configuration for a device: its screen, its lenses and the distance
  /// between the wearer's eyes.
  static forDevice(device: T.VrDeviceInfo): VrStereo {
    return new VrStereo(core.loadVrStereoConfig(device));
  }

  /// A device description that is somebody's headset rather than nobody's:
  /// raylib's own simulator numbers, which are an HD screen at 2160x1200 and
  /// the lens profile its examples use. Somewhere to start from, and every
  /// field is writable.
  static hmd(): T.VrDeviceInfo {
    return new T.VrDeviceInfo(
      2160, 1200, 0.133793, 0.0669, 0.041, 0.07, 0.07,
      [1, 0.22, 0.24, 0], [0.996, -0.004, 1.014, 0]);
  }

  /// Where each eye is looking, as the projection and the view offset the
  /// stereo pass uses. What a program computing its own matrices needs.
  get projection(): Matrix[] { return this.raw.projection; }
  get viewOffset(): Matrix[] { return this.raw.viewOffset; }

  begin(): void { core.beginVrStereoMode(this.raw); }
  end(): void { core.endVrStereoMode(); }
  /// Draw the body once, into both eyes.
  render(fn: () => void): void {
    core.beginVrStereoMode(this.raw);
    fn();
    core.endVrStereoMode();
  }

  unload(): void { core.unloadVrStereoConfig(this.raw); }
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

  draw(at: Vector3, opts?: DrawModelOptions): void {
    // The call with no options, which is nearly every one. See
    // `Texture.draw` in `./assets.ts` for what the general path costs.
    if (opts === undefined) {
      models.drawModel(this.raw, at, 1, WHITE);
      return;
    }
    const tint = opts.tint ?? WHITE;
    if (opts.rotation !== undefined) {
      models.drawModelEx(this.raw, at, opts.axis ?? new Vector3(0, 1, 0),
                         opts.rotation, new Vector3(1, 1, 1).scale(opts.scale ?? 1), tint);
      return;
    }
    models.drawModel(this.raw, at, opts.scale ?? 1, tint);
  }

  drawWires(at: Vector3, opts?: DrawModelOptions): void {
    if (opts === undefined) {
      models.drawModelWires(this.raw, at, 1, WHITE);
      return;
    }
    models.drawModelWires(this.raw, at, opts.scale ?? 1, opts.tint ?? WHITE);
  }

  /// The texture a material map uses. `MaterialMapIndex` in `ferrits:raylib/raylib`
  /// names the maps; `0` is the diffuse one, which is what "the texture" means
  /// for most models.
  setTexture(materialIndex: number, mapType: number, t: Texture): this {
    models.setMaterialTexture(
      models.getModelMaterialsAt(this.raw, materialIndex), mapType, t.raw);
    return this;
  }

  /// One of its materials, to put a shader or a colour on. Borrowed: it is the
  /// model's own, `unload` on it is a double free, and the model unloads it.
  material(index: number): Material {
    return new Material(models.getModelMaterialsAt(this.raw, index));
  }
  /// Which material a mesh is drawn with, for a model whose parts are
  /// different surfaces.
  useMaterial(meshIndex: number, materialIndex: number): this {
    models.setModelMeshMaterial(this.raw, meshIndex, materialIndex);
    return this;
  }

  /// Whether every mesh of it reached the GPU. A model that did not load
  /// throws at `load`, so this is about the upload rather than the file.
  get valid(): boolean { return models.isModelValid(this.raw); }

  // ------------------------------------------------------------- the skeleton

  /// How many bones its skeleton has, which is `0` for a model that is not
  /// rigged. An `Animation` fits only a model with the same number.
  get boneCount(): number {
    return models.getModelSkeletonBoneCount(models.getModelSkeleton(this.raw));
  }
  boneName(index: number): string {
    return models.getBoneInfoName(
      models.getModelSkeletonBonesAt(models.getModelSkeleton(this.raw), index));
  }
  /// Which bone this one hangs off, or `-1` for the root. What walking a
  /// skeleton up to its root is written with.
  boneParent(index: number): number {
    return models.getBoneInfoParent(
      models.getModelSkeletonBonesAt(models.getModelSkeleton(this.raw), index));
  }
  /// Where a bone is now, as the matrix the shader skins with. Written by
  /// `Animation.pose`, so it is the pose of the last frame stepped.
  boneMatrix(index: number): Matrix {
    return models.getModelBoneMatricesAt(this.raw, index);
  }

  unload(): void { models.unloadModel(this.raw); }
}

/// What a mesh is drawn with: a shader, and up to twelve maps of a texture, a
/// colour and a number each. `MaterialMapIndex` in `ferrits:raylib/raylib` names
/// the maps -- albedo, metalness, normal, roughness -- and `0` is the one that
/// means "the texture" for a model that has only one.
export class Material {
  readonly raw: T.Material;
  constructor(raw: T.Material) { this.raw = raw; }

  /// raylib's own: the default shader, a white albedo and the 1x1 white
  /// texture. What every generated mesh is drawn with until something says
  /// otherwise.
  static default(): Material { return new Material(models.loadMaterialDefault()); }
  /// Every material in an MTL file, in order.
  static load(path: string): Material[] {
    return models.loadMaterials(path).map((m) => new Material(m));
  }

  /// The program it draws with. **The material takes the shader over**: it is
  /// unloaded with the material, exactly as it is in C, so a shader given to
  /// one must not also be unloaded.
  get shader(): Shader { return new Shader(models.getMaterialShader(this.raw)); }
  set shader(s: Shader) { models.setMaterialShader(this.raw, s.raw); }

  /// One map, as the texture, colour and value it is.
  map(index: number): T.MaterialMap {
    return models.getMaterialMapsAt(this.raw, index);
  }
  setTexture(index: number, t: Texture): this {
    models.setMaterialTexture(this.raw, index, t.raw);
    return this;
  }
  /// The tint and the scalar of a map. What the two mean depends on the map:
  /// the albedo's colour is multiplied into the texture, and the roughness's
  /// value is the roughness.
  setColour(index: number, colour: Color, value = 0): this {
    models.setMaterialMap(this.raw, index, colour, value);
    return this;
  }

  unload(): void { models.unloadMaterial(this.raw); }
}

/// A skeletal animation: keyframe poses for every bone of a skeleton, and a
/// playhead through them.
///
/// raylib splits a rigged model in two -- the meshes and skeleton come from
/// `Model.load` and the animations from `Animation.load` on the same file --
/// so both halves are loaded and `fits` is what says they belong together.
///
///     const hero = Model.load("hero.iqm");
///     const [walk] = Animation.load("hero.iqm");
///     hero.material(0).shader = Shader.skinning();
///     await frame((dt) => {
///       walk.step(hero, dt);
///       camera.view(() => hero.draw(new Vector3(0, 0, 0)));
///     });
///
/// **The shader is not optional.** raylib is built here with GPU skinning, so
/// the bone matrices this writes are read by the vertex shader and the default
/// one has no bones in it: a model drawn without `Shader.skinning` renders its
/// bind pose however far the playhead has moved.
export class Animation {
  readonly raw: T.ModelAnimation;

  /// Where the playhead is, in frames. A fraction is a position **between**
  /// two keyframes, interpolated, which is what makes `step` smooth rather
  /// than stepped; a whole number is a keyframe exactly.
  frame = 0;
  /// How many frames a second the playhead runs at. raylib's own file formats
  /// carry a framerate that its loaders drop, so this is a number to set
  /// rather than one to read.
  fps = 30;

  constructor(raw: T.ModelAnimation) { this.raw = raw; }

  /// Every animation in a file, in order. IQM, glTF, GLB and M3D carry them;
  /// OBJ has none and answers an empty list.
  static load(path: string): Animation[] {
    return models.loadModelAnimations(path).map((a) => new Animation(a));
  }

  get name(): string { return models.getModelAnimationName(this.raw); }
  get frameCount(): number {
    return models.getModelAnimationKeyframeCount(this.raw);
  }
  get boneCount(): number { return models.getModelAnimationBoneCount(this.raw); }
  /// How long one pass through it lasts, in seconds, at the current `fps`.
  get duration(): number {
    return this.fps > 0 ? this.frameCount / this.fps : 0;
  }

  /// Whether this animation's skeleton is that model's. raylib compares the
  /// bone counts, which is the check it can make cheaply; a model and an
  /// animation from two different files usually differ there first.
  fits(model: Model): boolean {
    return models.isModelAnimationValid(model.raw, this.raw);
  }

  /// Put the model into the pose at `frame`, without moving the playhead.
  /// What a program driving the frame itself -- a scrubber, a pose picked by
  /// a state machine -- calls.
  pose(model: Model, frame: number): this {
    models.updateModelAnimation(model.raw, this.raw, frame);
    return this;
  }

  /// Advance the playhead by `dt` seconds and pose the model there. Wraps at
  /// the end, so a looping animation is this and nothing else.
  step(model: Model, dt: number): this {
    const n = this.frameCount;
    if (n > 0) {
      this.frame = (this.frame + dt * this.fps) % n;
      if (this.frame < 0) this.frame += n;
    }
    models.updateModelAnimation(model.raw, this.raw, this.frame);
    return this;
  }

  /// Both animations at once, `amount` of the way from this one to the other:
  /// `0` is all of this, `1` all of that. Each plays at its own playhead, so
  /// stepping both and blending between them is what a walk turning into a
  /// run is.
  blend(model: Model, other: Animation, amount: number): this {
    models.updateModelAnimationEx(model.raw, this.raw, this.frame,
                                  other.raw, other.frame, amount);
    return this;
  }

  /// Advance the playhead without posing anything, for the animation being
  /// blended *into* rather than played.
  advance(dt: number): this {
    const n = this.frameCount;
    if (n > 0) {
      this.frame = (this.frame + dt * this.fps) % n;
      if (this.frame < 0) this.frame += n;
    }
    return this;
  }

  unload(): void { models.unloadModelAnimation(this.raw); }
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
  static poly(sides: number, radius: number): Mesh {
    return new Mesh(models.genMeshPoly(sides, radius));
  }
  static hemisphere(radius: number, rings = 16, slices = 16): Mesh {
    return new Mesh(models.genMeshHemiSphere(radius, rings, slices));
  }
  /// Terrain from a greyscale image: black is the floor and white is `size.y`
  /// above it, one quad per pixel. `Image.perlin` is where the image comes
  /// from when there is no file.
  static heightmap(heightmap: Image, size: Vector3): Mesh {
    return new Mesh(models.genMeshHeightmap(heightmap.raw, size));
  }
  /// A maze from a black and white image: a wall where the pixel is white, a
  /// floor where it is black, `cubeSize` per pixel.
  static cubicmap(cubicmap: Image, cubeSize: Vector3): Mesh {
    return new Mesh(models.genMeshCubicmap(cubicmap.raw, cubeSize));
  }

  /// A mesh from vertex data a program built.
  ///
  /// `positions` is three floats a vertex and decides how many there are;
  /// everything else is optional and has to agree with that count or is
  /// refused by name. Without `indices` the positions are read three at a
  /// time as triangles.
  ///
  /// Nothing is on the GPU yet: `upload` is what puts it there, and a mesh
  /// that has not been uploaded draws nothing.
  ///
  ///     const m = Mesh.build({
  ///       positions: new Float32Array([0,0,0, 1,0,0, 0,1,0]),
  ///       normals: new Float32Array([0,0,1, 0,0,1, 0,0,1]),
  ///     }).upload();
  static build(data: MeshData): Mesh {
    return new Mesh(models.makeMesh(
      data.positions, data.texcoords ?? NO_FLOATS, data.normals ?? NO_FLOATS,
      data.colors ?? NO_BYTES, data.indices ?? NO_INDICES));
  }

  get vertexCount(): number { return models.getMeshVertexCount(this.raw); }
  get triangleCount(): number { return models.getMeshTriangleCount(this.raw); }
  get bounds(): T.BoundingBox { return models.getMeshBoundingBox(this.raw); }

  /// Onto the GPU. Every `Mesh.gen*` above has already done it; a mesh from
  /// `build` has not. `dynamic` says the buffers will be written again, which
  /// is what `update` needs and what costs nothing until it is.
  upload(dynamic = false): this {
    models.uploadMesh(this.raw, dynamic);
    return this;
  }

  /// New bytes for one attribute of a mesh uploaded `dynamic`, which is how a
  /// mesh deformed on the CPU reaches the GPU without being rebuilt. The index
  /// is the attribute's own: `0` positions, `1` texture coordinates, `2`
  /// normals, `3` colours, `6` indices.
  update(attribute: number, data: Uint8Array, offset = 0): this {
    models.updateMeshBuffer(this.raw, attribute, data, data.length, offset);
    return this;
  }

  /// Drawn once, with a material and a transform of its own. What a mesh that
  /// is not a whole `Model` is drawn with.
  draw(material: Material, transform: Matrix): void {
    models.drawMesh(this.raw, material.raw, transform);
  }

  /// Drawn once per matrix, in **one** draw call. A thousand trees, a field of
  /// grass, a particle system: `model.draw` a thousand times is a thousand
  /// round trips into the driver and this is one.
  ///
  /// The shader has to read the per-instance transform, which raylib binds to
  /// the `instanceTransform` attribute; `Shader.skinning` does not and the
  /// default one does not either.
  drawInstanced(material: Material, transforms: Matrix[]): void {
    const n = transforms.length;
    if (n === 0) return;
    if (instances.length < n * 16) instances = new Float32Array(n * 16);
    for (let i = 0; i < n; i++) pack(transforms[i]!, instances, i * 16);
    models.drawMeshInstanced(this.raw, material.raw, instances, n);
  }

  /// Normals from the geometry, which a mesh built by hand needs before it can
  /// be lit.
  computeTangents(): this { models.genMeshTangents(this.raw); return this; }
  /// Out to a file. The format comes from the extension: `.obj` or `.raw`.
  save(path: string): boolean { return models.exportMesh(this.raw, path); }
  toModel(): Model { return Model.fromMesh(this); }
  unload(): void { models.unloadMesh(this.raw); }
}

/// What `Mesh.build` takes: raylib's own vertex layout, one flat array per
/// attribute rather than an array of vertex objects. Flat is what the GPU
/// wants and what raylib already holds, so nothing is converted on the way
/// across.
export interface MeshData {
  /// Three floats a vertex: `x, y, z`. What decides the vertex count.
  positions: Float32Array;
  /// Two a vertex: `u, v`, with `0, 0` at the top left of the texture.
  texcoords?: Float32Array;
  /// Three a vertex, and they want to be unit length: a normal that is not is
  /// a surface lit as though it faced somewhere else.
  normals?: Float32Array;
  /// Four bytes a vertex: `r, g, b, a`.
  colors?: Uint8Array;
  /// Three a triangle, naming vertices. Without them the positions are read
  /// three at a time, which is a third of the sharing and three times the
  /// memory for a closed surface.
  indices?: Uint16Array;
}

// The empty arrays `build` passes for what it was not given. At module scope
// because an empty `TsArray` reaches the boundary as a null pointer, which is
// what raylib reads as "this mesh has none", and one allocated per call would
// be an allocation per mesh for nothing.
const NO_FLOATS = new Float32Array(0);
const NO_BYTES = new Uint8Array(0);
const NO_INDICES = new Uint16Array(0);

// The instance buffer, grown and never shrunk: a thousand instances is 64 KB
// and a frame that draws two batches of them should not ask the allocator for
// it twice.
let instances = new Float32Array(0);

// raylib's `Matrix` is declared column by column -- `m0, m4, m8, m12` is its
// first row -- so this is field order and not a transpose, and writing it the
// other way round is a scene where every instance is somewhere else.
function pack(m: Matrix, into: Float32Array, at: number): void {
  into[at] = m.m0; into[at + 1] = m.m4; into[at + 2] = m.m8; into[at + 3] = m.m12;
  into[at + 4] = m.m1; into[at + 5] = m.m5; into[at + 6] = m.m9; into[at + 7] = m.m13;
  into[at + 8] = m.m2; into[at + 9] = m.m6; into[at + 10] = m.m10; into[at + 11] = m.m14;
  into[at + 12] = m.m3; into[at + 13] = m.m7; into[at + 14] = m.m11; into[at + 15] = m.m15;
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
