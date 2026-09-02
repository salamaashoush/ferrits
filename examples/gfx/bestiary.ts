// A garden of animated creatures: every part of `tsllvm:gfx` in one frame.
//
// The other examples here each take one thing. `bounce.ts` is 2D drawing and
// the frame loop, `todo.ts` is raygui, `tetris.ts` is generated audio and
// particles, `coexist.ts` is the loop sharing its thread. This is the one that
// mixes them, because most of what a binding gets wrong only shows when two
// things are true at once:
//
//   * a **model loaded from a file**, with a **skeleton** and two
//     **animations** blended between, drawn with a **skinning shader**
//   * terrain from a **generated heightmap**, lit by a shader of its own
//   * a hundred crystals from a **mesh built vertex by vertex**, drawn
//     **instanced**: one draw call for all of them
//   * their bones drawn through **rlgl** in immediate mode, with the depth
//     test off so they show through
//   * the whole 3D scene rendered into a **`Canvas`** and drawn to the screen
//     through a **post-processing shader**
//   * a **2D HUD** over that, **raygui** over that
//   * a **sound** on every call and **music** underneath
//
// **Nothing here is a file in the repository.** The model is written by
// `./rig.ts` into an IQM the way `tetris.ts` writes its WAVs, the textures are
// `Image.perlin` and `Image.checked`, and the music is a chord built sample by
// sample. A clone with no assets beside it runs this.
//
//     tsllvm run examples/gfx/bestiary.ts
//
//     drag / arrows   orbit          wheel   zoom
//     space           call a creature  b     bones
//     w               wireframe        esc   quit
//
// raylib logs one warning at startup, about a texture beside the model that
// does not exist. That is the IQM material name, which is empty here because
// the texture is set from this program rather than loaded from a path.

import { closeSync, openSync, writeSync } from "node:fs";
import { tmpdir } from "node:os";
import {
  window, draw, frame, fps, gui, gl, input, mouse, Key,
  audio, Sound, Music, Wave,
  Camera3D, Model, Mesh, Material, Animation, Shader, Canvas, Image, Texture,
  draw3d, Matrix, Rectangle, Vector2, Vector3, Color,
  BLACK, WHITE, RAYWHITE, DARKGRAY, LIGHTGRAY, GOLD, SKYBLUE, LIME, ORANGE,
  MaterialMapIndex,
} from "tsllvm:gfx";
import { iqm, worm } from "./rig.ts";
import { wav } from "./wav.ts";

const WIDTH = 1100;
const HEIGHT = 680;

// ----------------------------------------------------------------- shaders
//
// One fragment shader for everything in the scene and three vertex shaders
// over it: the plain one, the skinning one `Shader.skinning` supplies, and the
// instanced one. Sharing the fragment half is the point -- the three differ
// only in where a vertex ends up, and nothing about how it is lit.

const LIT_FRAGMENT = `#version 330

in vec2 fragTexCoord;
in vec4 fragColor;
in vec3 fragNormal;

uniform sampler2D texture0;
uniform vec4 colDiffuse;
uniform vec3 sun;

out vec4 finalColor;

void main()
{
    vec4 texel = texture(texture0, fragTexCoord)*colDiffuse*fragColor;
    // Half-lambert, so the shadowed side is dark rather than black: a hard
    // terminator on an untextured surface reads as a bug rather than as light.
    float lambert = dot(normalize(fragNormal), normalize(sun))*0.5 + 0.5;
    finalColor = vec4(texel.rgb*(0.30 + 0.85*lambert*lambert), texel.a);
}
`;

const LIT_VERTEX = `#version 330

in vec3 vertexPosition;
in vec2 vertexTexCoord;
in vec3 vertexNormal;
in vec4 vertexColor;

uniform mat4 mvp;
uniform mat4 matNormal;

out vec2 fragTexCoord;
out vec4 fragColor;
out vec3 fragNormal;

void main()
{
    fragTexCoord = vertexTexCoord;
    fragColor = vertexColor;
    fragNormal = normalize(vec3(matNormal*vec4(vertexNormal, 0.0)));
    gl_Position = mvp*vec4(vertexPosition, 1.0);
}
`;

// The instanced one. raylib uploads the per-instance matrix as an attribute
// and leaves `mvp` holding the transform, view and projection **without** the
// model, so the instance's own matrix goes between them here rather than
// being folded in by the caller.
const INSTANCED_VERTEX = `#version 330

in vec3 vertexPosition;
in vec2 vertexTexCoord;
in vec3 vertexNormal;
in vec4 vertexColor;
in mat4 instanceTransform;

uniform mat4 mvp;

out vec2 fragTexCoord;
out vec4 fragColor;
out vec3 fragNormal;

void main()
{
    fragTexCoord = vertexTexCoord;
    fragColor = vertexColor;
    fragNormal = normalize(mat3(instanceTransform)*vertexNormal);
    gl_Position = mvp*instanceTransform*vec4(vertexPosition, 1.0);
}
`;

// What the scene is drawn through on its way to the screen: a vignette, a
// slow scanline, and a warmth that the slider controls. It reads the whole
// frame at once, which is what a `Canvas` is for.
const POST_FRAGMENT = `#version 330

in vec2 fragTexCoord;
in vec4 fragColor;

uniform sampler2D texture0;
uniform vec4 colDiffuse;
uniform float amount;
uniform float time;

out vec4 finalColor;

void main()
{
    vec2 uv = fragTexCoord;
    vec3 rgb = texture(texture0, uv).rgb;

    // Split the channels apart towards the edges, which is the cheapest
    // lens there is.
    vec2 off = (uv - 0.5)*0.006*amount;
    rgb.r = texture(texture0, uv + off).r;
    rgb.b = texture(texture0, uv - off).b;

    float vignette = 1.0 - amount*0.9*dot(uv - 0.5, uv - 0.5);
    float scan = 1.0 - amount*0.05*sin((uv.y + time*0.05)*900.0);
    rgb *= vignette*scan;
    rgb = mix(rgb, rgb*vec3(1.08, 1.0, 0.92), amount);

    finalColor = vec4(rgb, 1.0)*colDiffuse*fragColor;
}
`;

// ------------------------------------------------------------------- sound

const RATE = 22050;

/// The noise a creature makes when called: two sines a fifth apart, bent
/// upwards, under an envelope that opens fast and closes slowly.
function chirp(base: number): Uint8Array {
  const n = Math.floor(RATE * 0.35);
  const s = new Int16Array(n);
  for (let i = 0; i < n; i++) {
    const t = i / RATE;
    const u = i / n;
    const f = base * (1 + 0.7 * u * u);
    const env = Math.min(1, u * 24) * Math.exp(-4 * u);
    const v = Math.sin(2 * Math.PI * f * t) + 0.5 * Math.sin(3 * Math.PI * f * t);
    s[i] = Math.round(v * env * 7000);
  }
  return wav(s, RATE, 1);
}

/// Four seconds of a slow chord that loops: a drone, a fifth over it, and a
/// third that fades in and out so the loop point is not a seam.
function drone(): Uint8Array {
  const n = RATE * 4;
  const s = new Int16Array(n * 2);
  for (let i = 0; i < n; i++) {
    const t = i / RATE;
    const swell = 0.5 - 0.5 * Math.cos((2 * Math.PI * i) / n);
    const v = 0.40 * Math.sin(2 * Math.PI * 55 * t)
            + 0.22 * Math.sin(2 * Math.PI * 82.5 * t)
            + 0.18 * swell * Math.sin(2 * Math.PI * 138.6 * t)
            + 0.08 * Math.sin(2 * Math.PI * 110 * t + Math.sin(t * 0.7));
    // A little apart in the two ears, which is what makes a drone wide.
    s[i * 2] = Math.round(v * 5200);
    s[i * 2 + 1] = Math.round((v * 0.92 + 0.06 * Math.sin(2 * Math.PI * 55.3 * t)) * 5200);
  }
  return wav(s, RATE, 2);
}

// ------------------------------------------------------------------ the world

/// The model, written out and read back. `Model.load` wants a path, so the
/// bytes go through the filesystem exactly once.
function writeModel(): string {
  const path = `${tmpdir()}/tsllvm-bestiary.iqm`;
  const bytes = iqm(worm({ bones: 6, sides: 14, rings: 21, height: 3.6 }));
  const fd = openSync(path, "w");
  writeSync(fd, bytes, 0, bytes.length);
  closeSync(fd);
  return path;
}

/// One creature: where it is, which way it faces, and its own two playheads.
/// The playheads are per creature and not per animation, which is why
/// `Animation` carries `frame` and `step` moves it: two creatures playing the
/// same walk out of step is the ordinary case, not the exotic one.
class Creature {
  at: Vector3;
  facing: number;
  hue: Color;
  wave: Animation;
  coil: Animation;
  /// How far towards the coil it is. A call pushes it to 1 and it settles back.
  excited = 0;

  constructor(at: Vector3, facing: number, hue: Color, path: string) {
    this.at = at;
    this.facing = facing;
    this.hue = hue;
    const anims = Animation.load(path);
    this.wave = anims[0]!;
    this.coil = anims[1]!;
    // Each starts somewhere else in its own cycle, so a row of them does not
    // move as one thing.
    this.wave.frame = Math.random() * this.wave.frameCount;
    this.coil.frame = Math.random() * this.coil.frameCount;
    this.wave.fps = 16 + Math.random() * 10;
    this.coil.fps = 20;
  }

  step(model: Model, dt: number): void {
    this.excited = Math.max(0, this.excited - dt * 0.55);
    this.wave.advance(dt);
    this.coil.advance(dt);
    // Both playheads run always and the blend picks between them, so a
    // creature settling down does not snap back to the start of its wave.
    this.wave.blend(model, this.coil, this.excited);
  }

  unload(): void {
    this.wave.unload();
    this.coil.unload();
  }
}

/// The terrain, its own mesh and its own height lookup: the creatures stand on
/// it, so the same pixels have to answer both the GPU and the placement.
class Terrain {
  readonly model: Model;
  readonly size: Vector3;
  private readonly heights: Uint8Array;
  private readonly resolution: number;

  constructor(resolution: number, size: Vector3) {
    const image = Image.perlin(resolution, resolution, 0, 0, 5.5);
    // The pixels before the image becomes a mesh, because `Mesh.heightmap`
    // reads the same red channel and there is no way to ask the mesh
    // afterwards what height it gave a point.
    this.heights = image.pixels;
    this.resolution = resolution;
    this.size = size;
    this.model = Model.fromMesh(Mesh.heightmap(image, size));
    image.unload();
  }

  /// How high the ground is under a point, in the model's own space where the
  /// terrain runs from the origin to `size`.
  height(x: number, z: number): number {
    const i = Math.min(Math.max(Math.round((x / this.size.x) * this.resolution), 0),
                       this.resolution - 1);
    const j = Math.min(Math.max(Math.round((z / this.size.z) * this.resolution), 0),
                       this.resolution - 1);
    return (this.heights[(j * this.resolution + i) * 4]! / 255) * this.size.y;
  }
}

// ------------------------------------------------------------------ the scene

window.open(WIDTH, HEIGHT, "bestiary", { msaa: true });
audio.open();

const modelPath = writeModel();

// The terrain, centred on the origin by drawing it at minus half its size.
const GROUND = new Vector3(40, 3.2, 40);
const terrain = new Terrain(96, GROUND);
const groundAt = new Vector3(-GROUND.x / 2, 0, -GROUND.z / 2);

const litShader = Shader.fromSource(LIT_VERTEX, LIT_FRAGMENT);
const skinShader = Shader.skinning(LIT_FRAGMENT);
const scatterShader = Shader.fromSource(INSTANCED_VERTEX, LIT_FRAGMENT);
const post = Shader.fromSource("", POST_FRAGMENT);

const SUN = new Vector3(0.45, 1, 0.35).normalize();
for (const s of [litShader, skinShader, scatterShader]) {
  s.setVec3(s.location("sun"), SUN.x, SUN.y, SUN.z);
}
const postAmount = post.location("amount");
const postTime = post.location("time");

// Textures, generated. The ground is a two-tone check so its relief reads, and
// the creatures are a vertical gradient so the skinning is visible along their
// length.
const grass = Texture.fromImage(
  Image.checked(64, 64, 8, 8, new Color(74, 104, 62, 255), new Color(88, 122, 72, 255)));
terrain.model.setTexture(0, MaterialMapIndex.MATERIAL_MAP_ALBEDO, grass);
terrain.model.material(0).shader = litShader;

const skin = Texture.fromImage(
  Image.gradient(16, 128, new Color(240, 236, 210, 255), new Color(120, 92, 168, 255)));

// The creatures. Each loads its own animations, because a playhead per
// creature is what makes them move independently, and each holds the one model
// it draws.
const PACK = 7;
const creatures: Creature[] = [];
const bodies: Model[] = [];
for (let i = 0; i < PACK; i++) {
  const a = (i / PACK) * Math.PI * 2 + 0.4;
  const r = 5 + (i % 3) * 2.6;
  const x = Math.cos(a) * r;
  const z = Math.sin(a) * r;
  const y = terrain.height(x + GROUND.x / 2, z + GROUND.z / 2);
  const body = Model.load(modelPath);
  body.setTexture(0, MaterialMapIndex.MATERIAL_MAP_ALBEDO, skin);
  body.material(0).shader = skinShader;
  bodies.push(body);
  creatures.push(new Creature(
    new Vector3(x, y, z), (a * 180) / Math.PI,
    new Color(200 + ((i * 37) % 55), 190 - ((i * 23) % 60), 235 - ((i * 51) % 90), 255),
    modelPath));
}

// The crystals: an octahedron built vertex by vertex, drawn instanced. Eight
// faces, six vertices, and every vertex shared, which is what indices are for.
const CRYSTAL = crystal();
const crystalMaterial = Material.default();
crystalMaterial.shader = scatterShader;
crystalMaterial.setTexture(MaterialMapIndex.MATERIAL_MAP_ALBEDO, skin);
const scatter: Matrix[] = [];
for (let i = 0; i < 120; i++) {
  const a = Math.random() * Math.PI * 2;
  const r = 7 + Math.random() * 12;
  const x = Math.cos(a) * r;
  const z = Math.sin(a) * r;
  const y = terrain.height(x + GROUND.x / 2, z + GROUND.z / 2);
  const s = 0.18 + Math.random() * 0.34;
  scatter.push(Matrix.scaling(new Vector3(s, s * (1.4 + Math.random()), s))
    .multiply(Matrix.rotate(new Vector3(0, 1, 0), Math.random() * Math.PI))
    .multiply(Matrix.translate(new Vector3(x, y + s * 0.9, z))));
}

/// Six points and eight faces, wound counter-clockwise seen from outside.
function crystal(): Mesh {
  const p = new Float32Array([
    0, 1, 0,    1, 0, 0,    0, 0, 1,   -1, 0, 0,    0, 0, -1,    0, -1, 0,
  ]);
  const n = new Float32Array(p.length);
  for (let i = 0; i < 6; i++) {
    const v = new Vector3(p[i * 3]!, p[i * 3 + 1]!, p[i * 3 + 2]!).normalize();
    n[i * 3] = v.x; n[i * 3 + 1] = v.y; n[i * 3 + 2] = v.z;
  }
  return Mesh.build({
    positions: p,
    normals: n,
    texcoords: new Float32Array([0.5, 0, 0, 0.5, 0.33, 0.5, 0.66, 0.5, 1, 0.5, 0.5, 1]),
    indices: new Uint16Array([
      0, 1, 2,  0, 2, 3,  0, 3, 4,  0, 4, 1,
      5, 2, 1,  5, 3, 2,  5, 4, 3,  5, 1, 4,
    ]),
  }).upload();
}

const call = Sound.fromWave(Wave.fromMemory(".wav", chirp(420)));
const music = Music.fromMemory(".wav", drone());
music.looping = true;
music.play({ volume: 0.5 });

const canvas = Canvas.create(WIDTH, HEIGHT);
const screen = new Rectangle(0, 0, WIDTH, HEIGHT);

// The camera orbits, which is three numbers rather than a position.
let yaw = 0.7;
let pitch = 0.42;
let distance = 17;
const camera = Camera3D.lookingAt(new Vector3(0, 4, 17), new Vector3(0, 1.6, 0), 50);

let bones = false;
let wireframe = false;
let effect = 0.85;
let elapsed = 0;

// The panel and the five rows in it. The track is inset by `LABEL` on the left
// and `VALUE` on the right so that a slider's own two labels, which raygui
// draws outside the rectangle it is given, land inside the panel.
const LABEL = 44;
const VALUE = 40;
const PANEL = new Rectangle(16, HEIGHT - 250, 300, 210);
const ROW0 = PANEL.y + 38;
const ROW = 30;
const row = (i: number): Rectangle =>
  new Rectangle(PANEL.x + 12 + LABEL, ROW0 + i * ROW, PANEL.width - 24 - LABEL - VALUE, 20);
const box = (i: number): Rectangle =>
  new Rectangle(PANEL.x + 12 + LABEL, ROW0 + i * ROW, 20, 20);
const wide = (i: number): Rectangle =>
  new Rectangle(PANEL.x + 16, ROW0 + i * ROW, PANEL.width - 32, 24);

await frame((dt) => {
  elapsed += dt;
  // **Every frame**, or the stream stops after a fraction of a second. The
  // loop does not know which music is yours.
  music.update();

  // ------------------------------------------------------------- the input
  if (mouse.down(0) && mouse.x > 250) {
    yaw -= mouse.delta.x * 0.008;
    pitch = Math.min(Math.max(pitch - mouse.delta.y * 0.006, -0.2), 1.35);
  }
  yaw += input.axis(Key.Left, Key.Right) * dt * 1.4;
  pitch = Math.min(Math.max(pitch + input.axis(Key.Down, Key.Up) * dt, -0.2), 1.35);
  distance = Math.min(Math.max(distance - mouse.wheel * 1.6, 5), 34);
  if (input.pressed(Key.B)) bones = !bones;
  if (input.pressed(Key.W)) wireframe = !wireframe;
  if (input.pressed(Key.Space)) {
    call.play({ pitch: 0.75 + Math.random() * 0.7, pan: Math.random() * 2 - 1 });
    for (const c of creatures) c.excited = 1;
  }

  const flat = Math.cos(pitch) * distance;
  camera.position = new Vector3(Math.cos(yaw) * flat, 1.6 + Math.sin(pitch) * distance,
                                Math.sin(yaw) * flat);
  camera.target = new Vector3(0, 1.8, 0);

  for (let i = 0; i < creatures.length; i++) creatures[i]!.step(bodies[i]!, dt);

  // ---------------------------------------------------------- the 3D pass
  //
  // Into the canvas rather than to the screen, because the post shader below
  // reads the whole frame and cannot read one that has not been drawn.
  canvas.render(() => {
    draw.clear(new Color(24, 26, 38, 255));
    gl.wireframe = wireframe;
    camera.view(() => {
      terrain.model.draw(groundAt);
      CRYSTAL.drawInstanced(crystalMaterial, scatter);
      for (let i = 0; i < creatures.length; i++) {
        const c = creatures[i]!;
        bodies[i]!.draw(c.at, { rotation: c.facing, axis: new Vector3(0, 1, 0),
                                tint: c.hue });
      }
      if (bones) drawSkeletons();
    });
    gl.wireframe = false;
  });

  // ------------------------------------------------------ the screen pass
  post.setFloat(postAmount, effect);
  post.setFloat(postTime, elapsed);
  post.use(() => canvas.draw(screen));

  // ------------------------------------------------------------- the HUD
  //
  // Over the post pass rather than through it: text put through a chromatic
  // split is text nobody can read, and that is the whole reason the scene
  // goes through a canvas and the interface does not.
  draw.text("BESTIARY", new Vector2(24, 20), { size: 34, color: RAYWHITE });
  draw.text(`${creatures.length} creatures  ${scatter.length} crystals in one draw`,
            new Vector2(26, 58), { size: 16, color: LIGHTGRAY });
  draw.text(`${fps()} fps`, new Vector2(WIDTH - 92, 22), { size: 20, color: GOLD });
  draw.text("drag to orbit   wheel to zoom   space to call   b bones   w wire",
            new Vector2(PANEL.x + PANEL.width + 24, HEIGHT - 34),
            { size: 16, color: LIGHTGRAY });

  // ------------------------------------------------------------ the panel
  //
  // **A slider's two labels are drawn outside its rectangle**, the name to the
  // left and the value to the right, each a text padding away. So the
  // rectangle is not the control's footprint and a panel sized to the
  // rectangles has its labels hanging over both edges. `PANEL` below is the
  // panel, `TRACK` the rectangles inside it, and the gap between them on
  // either side is what the labels get.
  gui.panel(PANEL, "the garden");
  effect = gui.slider(row(0), effect, 0, 1, "lens", `${Math.round(effect * 100)}%`);
  const blend = creatures[0]!.excited;
  gui.progressBar(row(1), blend, 0, 1, "coil", `${Math.round(blend * 100)}%`);
  bones = gui.checkBox(box(2), "  skeleton", bones);
  wireframe = gui.checkBox(box(3), "  wireframe", wireframe);
  if (gui.button(wide(4), "call them")) {
    call.play({ pitch: 0.9 });
    for (const c of creatures) c.excited = 1;
  }
});

/// Every creature's skeleton, as a line from each bone to the next, drawn
/// through rlgl in immediate mode.
///
/// This is what the `gl` layer is for: there is no `draw3d.skeleton`, there
/// should not be, and a program that wants one should not have to leave
/// TypeScript to write it. The depth test goes off for the duration so the
/// bones show through the body, which is the whole point of drawing them.
function drawSkeletons(): void {
  gl.depthTest = false;
  gl.lines(() => {
    for (let i = 0; i < creatures.length; i++) {
      const c = creatures[i]!;
      const body = bodies[i]!;
      const turn = Matrix.rotate(new Vector3(0, 1, 0), (c.facing * Math.PI) / 180);
      const place = turn.multiply(Matrix.translate(c.at));
      gl.colour(i === 0 ? ORANGE : LIME);
      let previous: Vector3 | null = null;
      for (let b = 0; b < body.boneCount; b++) {
        // A bone matrix is the move from the bind pose to now, so where the
        // bone *is* is its rest position put through it, and then through the
        // model's own placement in the world.
        const rest = new Vector3(0, (b * 3.6) / (body.boneCount - 1), 0);
        const at = rest.transform(body.boneMatrix(b)).transform(place);
        if (previous !== null) {
          gl.vertex(previous);
          gl.vertex(at);
        }
        previous = at;
      }
    }
  });
  gl.depthTest = true;
}
