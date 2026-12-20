// rlgl, raylib's own OpenGL abstraction, under this layer's shape.
//
// Everything above this file draws a thing: `texture.draw(at)`,
// `model.draw(at)`, `draw.circle(...)`. This is the floor under all of it --
// raylib itself is written against rlgl -- and it is here for the pass that
// has no name yet: a shape nothing above draws, a blend nothing above sets, a
// depth test turned off for one object.
//
//     gl.triangles(() => {
//       gl.colour(RED);
//       gl.vertex(a); gl.vertex(b); gl.vertex(c);
//     });
//
// Three things follow this layer's shape rather than rlgl's:
//
//   * **A pair takes what goes between it.** `rlBegin`/`rlEnd`,
//     `rlPushMatrix`/`rlPopMatrix`, `rlEnableFramebuffer`/`rlDisable...`: each
//     is a function taking the body, so an early `return` or a throw in the
//     middle cannot leave the state machine holding something.
//   * **State is a property.** `gl.depthTest = false` rather than
//     `rlDisableDepthTest()`, because the pair of calls is one setting and
//     writing it as two names is how a program ends up with the wrong one.
//   * **Colours are `Color` and matrices are `Matrix`**, not four bytes and
//     sixteen floats.
//
// `ferrits:raylib/raylib` still has all 162 entry points under rlgl's own names,
// so a C example ports across a line at a time, and nothing here hides one.
//
// ## The batch, which is why a draw does not happen when you write it
//
// rlgl does not talk to the driver per shape. It appends vertices to a batch
// and submits the batch when it fills, when the texture changes, or at
// `endDrawing`. That is why `takeScreenshot` inside a frame sees the
// background: the frame has been described and not yet drawn. `gl.flush()` is
// the submission, and it is what to reach for when something has to have
// happened before the next line runs.

import * as raw from "./raw/gl";
import { Matrix, Rectangle, Vector2, Vector3 } from "@ferrits/math/linear";
import { Color } from "@ferrits/math/colors";
import { Texture, Shader } from "./assets";

/// What a run of vertices between `begin` and `end` is read as. rlgl keeps
/// GL's own numbers, and these are the three it batches.
export const enum Primitive {
  Lines = 0x0001,
  Triangles = 0x0004,
  /// Four vertices a face. rlgl turns each into two triangles on the way to
  /// the driver, because core OpenGL dropped quads.
  Quads = 0x0007,
}

/// Which stack the matrix calls below apply to.
export const enum MatrixStack {
  Modelview = 0x1700,
  Projection = 0x1701,
  Texture = 0x1702,
}

/// Which attachment point of a framebuffer a texture is bound to.
export const enum Attachment {
  Colour0 = 0,
  Depth = 100,
  Stencil = 200,
}

/// What kind of thing is being attached.
export const enum AttachmentKind {
  Texture2D = 100,
  Renderbuffer = 200,
}

class Gl {
  // ------------------------------------------------------------ immediate mode

  /// A run of vertices, read as whatever `mode` says. The three below are the
  /// ones worth naming; this is for anything else.
  primitive(mode: number, fn: () => void): void {
    raw.rlBegin(mode);
    fn();
    raw.rlEnd();
  }

  /// Pairs of vertices, each pair a segment.
  lines(fn: () => void): void { this.primitive(Primitive.Lines, fn); }
  /// Threes of vertices, each three a triangle, counter-clockwise for a face
  /// that points at the camera.
  triangles(fn: () => void): void { this.primitive(Primitive.Triangles, fn); }
  /// Fours of vertices, each four a face.
  quads(fn: () => void): void { this.primitive(Primitive.Quads, fn); }

  /// One vertex, in whatever space the modelview stack is in.
  vertex(v: Vector3): void { raw.rlVertex3f(v.x, v.y, v.z); }
  /// The same in two dimensions, which is what a screen-space pass writes.
  vertex2(v: Vector2): void { raw.rlVertex2f(v.x, v.y); }
  /// Spelled out, for the loop that has three numbers rather than a vector.
  vertexAt(x: number, y: number, z = 0): void { raw.rlVertex3f(x, y, z); }

  /// Where in the current texture the next vertices read from, `0, 0` at its
  /// top left. State, so it applies to every vertex until it is set again.
  texCoord(u: number, v: number): void { raw.rlTexCoord2f(u, v); }
  /// Which way the surface faces, for a shader that lights it.
  normal(n: Vector3): void { raw.rlNormal3f(n.x, n.y, n.z); }
  colour(c: Color): void { raw.rlColor4ub(c.r, c.g, c.b, c.a); }

  // ------------------------------------------------------------ the matrices

  /// Push the current matrix, run the body, pop it. Every `translate`,
  /// `rotate` and `scale` inside is undone at the end, which is what makes a
  /// nested transform safe to write.
  push(fn: () => void): void {
    raw.rlPushMatrix();
    fn();
    raw.rlPopMatrix();
  }

  /// Which stack `translate` and the rest apply to. Modelview unless a
  /// projection is being replaced.
  stack(mode: number): void { raw.rlMatrixMode(mode); }
  identity(): void { raw.rlLoadIdentity(); }
  translate(v: Vector3): void { raw.rlTranslatef(v.x, v.y, v.z); }
  /// Degrees, about an axis.
  rotate(degrees: number, axis: Vector3): void {
    raw.rlRotatef(degrees, axis.x, axis.y, axis.z);
  }
  scale(v: Vector3): void { raw.rlScalef(v.x, v.y, v.z); }
  /// Multiply the current matrix by another, which is how a transform a
  /// program computed itself is applied.
  multiply(m: Matrix): void { raw.rlMultMatrixf(pack(m)); }

  /// A perspective projection, as its six clipping planes.
  frustum(left: number, right: number, bottom: number, top: number,
          near: number, far: number): void {
    raw.rlFrustum(left, right, bottom, top, near, far);
  }
  /// A parallel one, which is what a 2D pass and an isometric view use.
  ortho(left: number, right: number, bottom: number, top: number,
        near: number, far: number): void {
    raw.rlOrtho(left, right, bottom, top, near, far);
  }
  /// Where the near and far planes are for everything drawn after, which is
  /// what a scene that is very large or very small has to move.
  clipPlanes(near: number, far: number): void { raw.rlSetClipPlanes(near, far); }

  get modelview(): Matrix { return raw.rlGetMatrixModelview(); }
  set modelview(m: Matrix) { raw.rlSetMatrixModelview(m); }
  get projection(): Matrix { return raw.rlGetMatrixProjection(); }
  set projection(m: Matrix) { raw.rlSetMatrixProjection(m); }
  /// The transform raylib is applying on top of the modelview, which is what
  /// `BeginMode3D` and a model's own matrix go into.
  get transform(): Matrix { return raw.rlGetMatrixTransform(); }

  // ----------------------------------------------------------------- the state
  //
  // **Every setter here submits the batch first**, and that is not an
  // optimisation to remove.
  //
  // rlgl holds described-but-not-yet-drawn geometry, and the driver applies
  // whatever state is current when the batch finally goes out. So turning the
  // depth test off for one object and on again afterwards, without a
  // submission between, turns it off for *everything* described in that frame
  // and then on again before any of it is drawn. What that produces is a scene
  // where the sorting is wrong and nothing in the program says so.
  //
  // raylib's own `BeginBlendMode` and `BeginScissorMode` submit for the same
  // reason. A pass sets these once and draws many things, so the cost is per
  // pass and not per draw.

  /// Whether a nearer fragment hides a further one. Off is what a HUD drawn
  /// over a 3D scene wants, and what a transparent surface sorted by hand
  /// wants.
  set depthTest(on: boolean) {
    raw.rlDrawRenderBatchActive();
    if (on) raw.rlEnableDepthTest(); else raw.rlDisableDepthTest();
  }
  /// Whether drawing *writes* depth. Off with the test still on is how
  /// transparent geometry is drawn without occluding what comes after it.
  set depthMask(on: boolean) {
    raw.rlDrawRenderBatchActive();
    if (on) raw.rlEnableDepthMask(); else raw.rlDisableDepthMask();
  }
  /// Whether a face pointing away from the camera is skipped. Off is what a
  /// mesh with inconsistent winding, or one meant to be seen from inside,
  /// needs.
  set backfaceCulling(on: boolean) {
    raw.rlDrawRenderBatchActive();
    if (on) raw.rlEnableBackfaceCulling(); else raw.rlDisableBackfaceCulling();
  }
  /// Which face is the back one. `0` front, `1` back, and back is the default.
  set cullFace(mode: number) {
    raw.rlDrawRenderBatchActive();
    raw.rlSetCullFace(mode);
  }
  /// Whether alpha blends. Off makes every draw opaque whatever its alpha.
  set blending(on: boolean) {
    raw.rlDrawRenderBatchActive();
    if (on) raw.rlEnableColorBlend(); else raw.rlDisableColorBlend();
  }
  /// How it blends. `BlendMode` in `ferrits:raylib/raylib` names them: alpha,
  /// additive, multiplied, add colours, subtract colours.
  set blendMode(mode: number) {
    raw.rlDrawRenderBatchActive();
    raw.rlSetBlendMode(mode);
  }
  /// Which channels are written at all, for a pass that only wants depth or
  /// only wants alpha.
  colourMask(r: boolean, g: boolean, b: boolean, a: boolean): void {
    raw.rlDrawRenderBatchActive();
    raw.rlColorMask(r, g, b, a);
  }
  /// Triangles as their edges. What a debug view of a mesh is.
  set wireframe(on: boolean) {
    raw.rlDrawRenderBatchActive();
    if (on) raw.rlEnableWireMode(); else raw.rlDisableWireMode();
  }
  set pointMode(on: boolean) {
    raw.rlDrawRenderBatchActive();
    if (on) raw.rlEnablePointMode(); else raw.rlDisablePointMode();
  }
  set lineWidth(px: number) {
    raw.rlDrawRenderBatchActive();
    raw.rlSetLineWidth(px);
  }
  get lineWidth(): number { return raw.rlGetLineWidth(); }
  set pointSize(px: number) {
    raw.rlDrawRenderBatchActive();
    raw.rlSetPointSize(px);
  }
  get pointSize(): number { return raw.rlGetPointSize(); }
  set smoothLines(on: boolean) {
    raw.rlDrawRenderBatchActive();
    if (on) raw.rlEnableSmoothLines(); else raw.rlDisableSmoothLines();
  }

  /// Clip everything drawn in the body to a rectangle, in pixels from the top
  /// left of the window. What a panel that scrolls its contents is drawn
  /// inside.
  clip(area: Rectangle, fn: () => void): void {
    // For the reason above: rlgl would otherwise submit the shapes written
    // before this call under the scissor set by it.
    raw.rlDrawRenderBatchActive();
    raw.rlEnableScissorTest();
    raw.rlScissor(area.x, area.y, area.width, area.height);
    fn();
    raw.rlDrawRenderBatchActive();
    raw.rlDisableScissorTest();
  }

  // ------------------------------------------------------- textures and shaders

  /// What the next vertices sample. `null` is rlgl's own 1x1 white texture,
  /// which is what an untextured shape is drawn against and not "no texture
  /// at all": the fragment shader samples something either way.
  ///
  /// rlgl submits the batch when this changes, so a pass alternating between
  /// two textures per shape is a draw call per shape.
  set texture(t: Texture | null) {
    raw.rlSetTexture(t === null ? 0 : t.raw.id);
  }

  /// Draw the body with a shader bound directly, below `beginShaderMode`.
  /// `shader.use` is the one to reach for; this is for a pass that is setting
  /// up its own uniforms and vertex arrays and does not want raylib's batch
  /// touched.
  useShader(shader: Shader, fn: () => void): void {
    raw.rlEnableShader(shader.id);
    fn();
    raw.rlDisableShader();
  }

  /// A `mat4` uniform by location, which is what a shader drawing something
  /// rlgl's own matrix stack does not know about needs.
  setMatrix(location: number, m: Matrix): void {
    raw.rlSetUniformMatrix(location, m);
  }
  /// An array of them, as sixteen floats each in raylib's field order. What
  /// the bone matrices of a skinned model are uploaded as.
  setMatrices(location: number, m: Float32Array, count: number): void {
    raw.rlSetUniformMatrices(location, m, count);
  }
  /// A texture in a sampler uniform, by texture id.
  setSampler(location: number, t: Texture): void {
    raw.rlSetUniformSampler(location, t.raw.id);
  }
  /// Where a uniform or an attribute lives in a shader, by id rather than
  /// through a `Shader`.
  uniformAt(shaderId: number, name: string): number {
    return raw.rlGetLocationUniform(shaderId, name);
  }
  attributeAt(shaderId: number, name: string): number {
    return raw.rlGetLocationAttrib(shaderId, name);
  }

  // ------------------------------------------------------------ the framebuffer

  /// Draw the body into a framebuffer by id, and put the old one back
  /// afterwards -- the old one and not the screen, so this nests.
  ///
  /// `Canvas` is the shaped version of this and is what a program wants
  /// nearly always. This is for a framebuffer with more than one colour
  /// attachment, or one raylib did not make.
  target(id: number, fn: () => void): void {
    const was = raw.rlGetActiveFramebuffer();
    raw.rlEnableFramebuffer(id);
    fn();
    raw.rlDrawRenderBatchActive();
    if (was === 0) raw.rlDisableFramebuffer(); else raw.rlEnableFramebuffer(was);
  }

  /// An empty framebuffer, to attach textures to.
  createTarget(): number { return raw.rlLoadFramebuffer(); }
  attach(id: number, textureId: number, point: number, kind: number,
         mipLevel = 0): void {
    raw.rlFramebufferAttach(id, textureId, point, kind, mipLevel);
  }
  /// Whether the driver will actually draw into it. A framebuffer whose
  /// attachments do not agree about size or format is incomplete and silently
  /// draws nothing.
  complete(id: number): boolean { return raw.rlFramebufferComplete(id); }
  unloadTarget(id: number): void { raw.rlUnloadFramebuffer(id); }

  /// Copy a rectangle of one framebuffer into another, on the GPU. What
  /// resolving a multisampled target or downscaling a bloom pass is.
  blit(from: Rectangle, to: Rectangle, mask: number): void {
    raw.rlBlitFramebuffer(from.x, from.y, from.width, from.height,
                          to.x, to.y, to.width, to.height, mask);
  }

  // ------------------------------------------------------------ the batch

  /// Submit everything described so far.
  ///
  /// rlgl batches until the buffer fills or the texture changes, so a shape
  /// written is not a shape drawn. This is what makes the difference: before
  /// reading pixels back, before a state change that has to apply only to
  /// what comes next, before handing the context to something else.
  flush(): void { raw.rlDrawRenderBatchActive(); }

  /// Whether `n` more vertices fit in the current batch. `false` means the
  /// next `vertex` submits it, which matters only where a primitive must not
  /// be split across two draws.
  fits(n: number): boolean { return raw.rlCheckRenderBatchLimit(n); }

  /// Which part of the window is drawn into, in pixels.
  viewport(x: number, y: number, width: number, height: number): void {
    raw.rlViewport(x, y, width, height);
  }

  /// The colour the next `clear` writes.
  set clearColour(c: Color) { raw.rlClearColor(c.r, c.g, c.b, c.a); }
  /// Colour and depth, both.
  clear(): void { raw.rlClearScreenBuffers(); }

  // ------------------------------------------------------------ what it is

  /// Which GL rlgl was compiled against: `1` is 1.1, `2` is 2.1, `3` is 3.3,
  /// `4` is ES 2.0, `5` is ES 3.0. This build is 3.3.
  get version(): number { return raw.rlGetVersion(); }
  get width(): number { return raw.rlGetFramebufferWidth(); }
  get height(): number { return raw.rlGetFramebufferHeight(); }
  /// rlgl's own 1x1 white texture and default shader, which is what "no
  /// texture" and "no shader" mean to a draw call.
  get defaultTexture(): number { return raw.rlGetTextureIdDefault(); }
  get defaultShader(): number { return raw.rlGetShaderIdDefault(); }

  /// Ask the driver whether anything has gone wrong, and log it. A GL error
  /// is sticky and silent otherwise: the frame after the mistake looks the
  /// same as the frame before it.
  checkErrors(): void { raw.rlCheckErrors(); }
}

export const gl = new Gl();

// One scratch, at module scope. `rlMultMatrixf` takes sixteen floats and is
// called per transform per frame; an array per call would be an allocation per
// transform.
const scratch = new Float32Array(16);

// raylib's `Matrix` is declared column by column -- `m0, m4, m8, m12` is the
// first *row* -- so this is field order and not a transpose. Writing it the
// other way round renders a scene that is nearly right, which is the worst
// kind of wrong.
function pack(m: Matrix): Float32Array {
  scratch[0] = m.m0; scratch[1] = m.m4; scratch[2] = m.m8; scratch[3] = m.m12;
  scratch[4] = m.m1; scratch[5] = m.m5; scratch[6] = m.m9; scratch[7] = m.m13;
  scratch[8] = m.m2; scratch[9] = m.m6; scratch[10] = m.m10; scratch[11] = m.m14;
  scratch[12] = m.m3; scratch[13] = m.m7; scratch[14] = m.m11; scratch[15] = m.m15;
  return scratch;
}
