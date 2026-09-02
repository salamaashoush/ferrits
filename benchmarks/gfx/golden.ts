// What stands in for `conformance.sh` here.
//
// node has no `tsllvm:gfx`, so nothing this binding does can be checked against
// node's answer. What can be checked is the pixels: draw known shapes into a
// render target with no window on the screen, read them back, and hash them. A
// marshalling mistake -- a colour packed the wrong way round, a rectangle whose
// width and height swapped, a matrix transposed -- changes the hash, and this
// says which case changed rather than that something did.
//
// The hash is FNV-1a over the RGBA bytes, which needs no dependency and is
// stable across machines. What is *not* stable across machines is anything the
// GPU decides: antialiasing, sub-pixel coverage, filtering. So every case here
// is drawn with hard edges and no filtering, and the checks are on properties
// -- this pixel is this colour, this many pixels are not the background -- with
// the hash printed beside them for a human comparing two runs on one machine.
//
//     tsllvm run benchmarks/gfx/golden.ts

import { closeSync, openSync, writeSync } from "node:fs";
import { tmpdir } from "node:os";
import {
  window, draw, Canvas, Image, Texture, Camera, Font, TextBuffer,
  Camera3D, Model, Mesh, Material, Animation, Shader, VrStereo, gl, draw3d,
  collide3d,
  audio, Stream, Wave, Music,
  Vector2, Rectangle, Color, Matrix, Vector3, Ray, BoundingBox,
  RED, GREEN, BLUE, WHITE, BLACK, BLANK, MaterialMapIndex,
} from "tsllvm:gfx";
import { iqm, worm } from "../../examples/gfx/rig.ts";
import { wav } from "../../examples/gfx/wav.ts";

const W = 200;
const H = 200;

let failures = 0;

function check(name: string, got: string, want: string): void {
  const ok = got === want;
  if (!ok) failures++;
  console.log(`${ok ? "ok  " : "FAIL"}  ${name}${ok ? "" : `: ${got} != ${want}`}`);
}

/// FNV-1a over the bytes, as eight hex digits.
function hash(bytes: Uint8Array): string {
  let h = 0x811c9dc5;
  for (let i = 0; i < bytes.length; i++) {
    h ^= bytes[i]!;
    // The 32-bit FNV prime, multiplied without leaving what a double holds
    // exactly: `h * 16777619` overflows 2^53 for a large `h`, so the two
    // halves are multiplied apart and recombined modulo 2^32.
    const lo = (h & 0xffff) * 16777619;
    const hi = ((h >>> 16) * 16777619) & 0xffff;
    h = ((((hi << 16) >>> 0) + lo) >>> 0);
  }
  return h.toString(16).padStart(8, "0");
}

/// The colour at a pixel, from the RGBA bytes `Image.pixels` answers.
function at(px: Uint8Array, x: number, y: number): Color {
  const i = (y * W + x) * 4;
  return new Color(px[i]!, px[i + 1]!, px[i + 2]!, px[i + 3]!);
}

function countNot(px: Uint8Array, bg: Color): number {
  let n = 0;
  for (let i = 0; i < px.length; i += 4) {
    if (px[i] !== bg.r || px[i + 1] !== bg.g || px[i + 2] !== bg.b) n++;
  }
  return n;
}

/// Draw into an offscreen target and read the pixels back.
function render(fn: () => void): Uint8Array {
  canvas.render(() => {
    draw.clear(BLACK);
    fn();
  });
  const img = Image.fromTexture(canvas.texture);
  // A render target is stored bottom-up, which `Canvas.draw` flips on the way
  // to the screen. Reading it back has to flip too, or every `y` here is
  // measured from the wrong edge.
  img.flipV();
  const px = img.pixels;
  img.unload();
  return px;
}

// A window is needed for a GL context even when nothing is drawn on it. Hidden,
// so a gate running beside other work does not put one on somebody's screen.
window.open(W, H, "golden", { undecorated: true });
const canvas = Canvas.create(W, H);

// ------------------------------------------------------------ the colours

// The one that catches a colour packed backwards, which is the mistake this
// binding is most able to make: `Color` is four bytes in C and one `i64` here.
{
  const px = render(() => {
    draw.rect(new Rectangle(0, 0, 100, 100), RED);
    draw.rect(new Rectangle(100, 0, 100, 100), GREEN);
    draw.rect(new Rectangle(0, 100, 100, 100), BLUE);
    draw.rect(new Rectangle(100, 100, 100, 100), WHITE);
  });
  check("red is red", at(px, 50, 50).toString(), RED.toString());
  check("green is green", at(px, 150, 50).toString(), GREEN.toString());
  check("blue is blue", at(px, 50, 150).toString(), BLUE.toString());
  check("white is white", at(px, 150, 150).toString(), WHITE.toString());
  console.log(`      quadrants ${hash(px)}`);
}

// The round trip through the packed form, which is what every parameter takes.
{
  const c = new Color(11, 22, 33, 255);
  check("rgba packs as 0xRRGGBBAA", c.rgba.toString(16), "b1621ff");
  check("rgba unpacks", `${c.r},${c.g},${c.b},${c.a}`, "11,22,33,255");
  check("Color.of round trips", Color.of(c.rgba).toString(), c.toString());
  check("hex is the same order", Color.hex("#0b1621").rgba.toString(16), "b1621ff");
}

// ------------------------------------------------------------- the shapes

{
  const px = render(() => {
    // A rectangle whose width and height differ, so a swap is visible.
    draw.rect(new Rectangle(20, 40, 60, 20), RED);
  });
  check("rect origin", at(px, 21, 41).toString(), RED.toString());
  check("rect is 60 wide", at(px, 78, 41).toString(), RED.toString());
  check("rect is not 60 tall", at(px, 21, 78).toString(), BLACK.toString());
  check("rect area", `${countNot(px, BLACK)}`, `${60 * 20}`);
}

{
  const px = render(() => draw.circle(new Vector2(100, 100), 40, GREEN));
  check("circle centre", at(px, 100, 100).toString(), GREEN.toString());
  check("circle inside", at(px, 100, 70).toString(), GREEN.toString());
  check("circle outside", at(px, 100, 40).toString(), BLACK.toString());
}

{
  // A line from corner to corner: the point of it is that `drawLineEx` takes
  // two `Vector2`s flattened into four doubles, in that order.
  const px = render(() => draw.line(new Vector2(0, 0), new Vector2(199, 199), WHITE, 3));
  check("line start", at(px, 2, 2).toString(), WHITE.toString());
  check("line middle", at(px, 100, 100).toString(), WHITE.toString());
  check("line off the diagonal", at(px, 100, 40).toString(), BLACK.toString());
}

// ------------------------------------------------------------- the window

// A `Camera` travels through a `Float64Array` window rather than as arguments,
// which is the other marshalling path and the one with an off-by-one available
// in it. Offsetting the camera by exactly the rectangle's position puts the
// rectangle at the origin.
{
  const cam = new Camera();
  cam.target = new Vector2(20, 40);
  cam.offset = new Vector2(0, 0);
  cam.zoom = 1;
  const px = render(() => {
    cam.view(() => draw.rect(new Rectangle(20, 40, 60, 20), RED));
  });
  check("camera moved the world", at(px, 2, 2).toString(), RED.toString());
  check("camera left nothing behind", at(px, 30, 50).toString(), BLACK.toString());
}

// A `Matrix` is sixteen floats through the same window, in raylib's own field
// order. An identity that came back transposed would still be an identity, so
// this uses a translation, where it would not.
{
  const m = Matrix.translate(new Vector3(3, 5, 7));
  check("matrix translation is in m12..m14", `${m.m12},${m.m13},${m.m14}`, "3,5,7");
  const p = new Vector3(1, 1, 1).transform(m);
  check("matrix transforms a point", `${p.x},${p.y},${p.z}`, "4,6,8");
}

// ------------------------------------------------------------- the texture

// An image round trip: pixels in, texture out, pixels back. This is the
// `Uint8Array` boundary and the one that catches a stride mistake.
{
  const img = Image.colour(4, 2, BLUE);
  img.drawRect(new Rectangle(0, 0, 1, 1), RED);
  const px = img.pixels;
  check("image is width * height * 4", `${px.length}`, "32");
  check("image pixel 0 is what was drawn", `${px[0]},${px[1]},${px[2]}`,
        `${RED.r},${RED.g},${RED.b}`);
  check("image pixel 1 is the fill", `${px[4]},${px[5]},${px[6]}`,
        `${BLUE.r},${BLUE.g},${BLUE.b}`);
  // Row 1 starts at 4 pixels in, which is where a stride mistake shows.
  check("image row 1 is the fill", `${px[16]},${px[17]},${px[18]}`,
        `${BLUE.r},${BLUE.g},${BLUE.b}`);
  const tex = Texture.fromImage(img);
  check("texture keeps the size", `${tex.width}x${tex.height}`, "4x2");
  tex.unload();
  img.unload();
}

// --------------------------------------------------------------- the text

{
  const px = render(() => draw.text("|", new Vector2(10, 10), { size: 40, color: WHITE }));
  const drawn = countNot(px, BLACK);
  check("text drew something", `${drawn > 0}`, "true");
  check("text did not fill the screen", `${drawn < W * H / 4}`, "true");
}

// ------------------------------------------------- the empty array is null

// raylib pairs every buffer with its length and reads a null one as "use the
// default". A `TsArray` of length zero still has a payload, so handing it over
// was a live pointer with a count of zero, and `Font.load` with no codepoints
// came back with two glyphs instead of the 95 raylib bakes by default.
{
  const f = Font.default();
  check("the default font has its glyphs", `${f.glyphCount > 90}`, "true");
  // The same rule from the other side: an empty run of points draws nothing
  // rather than reading through a pointer to a payload that holds none.
  const px = render(() => {
    draw.polyline(new Float32Array(0), RED);
    draw.rect(new Rectangle(0, 0, 4, 4), GREEN);
  });
  check("an empty polyline drew nothing", `${countNot(px, BLACK)}`, "16");
}

// -------------------------------------------------------- the shape wrappers
//
// Every one of these is a hand-written wrapper over a raylib call, and an
// argument in the wrong order draws something plausible. The checks are on
// where the pixels are.

{
  // raylib draws nothing for a triangle wound the wrong way, so `draw.triangle`
  // reorders. Both windings have to produce the same triangle, and that is a
  // behaviour this layer invented rather than inherited.
  const a = new Vector2(100, 40);
  const b = new Vector2(40, 160);
  const c = new Vector2(160, 160);
  const cw = render(() => draw.triangle(a, b, c, RED));
  const ccw = render(() => draw.triangle(a, c, b, RED));
  check("a triangle wound one way draws", at(cw, 100, 120).toString(), RED.toString());
  check("a triangle wound the other way draws", at(ccw, 100, 120).toString(), RED.toString());
  check("both windings cover the same area",
        `${Math.abs(countNot(cw, BLACK) - countNot(ccw, BLACK)) < 8}`, "true");
}

{
  // A rounded rectangle has its corners cut and its middle filled.
  const r = new Rectangle(40, 40, 120, 120);
  const px = render(() => draw.rect(r, GREEN, { rounded: 0.5, segments: 12 }));
  check("a rounded rect fills its middle", at(px, 100, 100).toString(), GREEN.toString());
  check("a rounded rect cuts its corner", at(px, 42, 42).toString(), BLACK.toString());
}

{
  // A gradient runs top to bottom, so the two ends differ and the top is the
  // colour that was given first.
  const r = new Rectangle(40, 40, 120, 120);
  const px = render(() => draw.rect(r, RED, { gradientTo: BLUE }));
  const top = at(px, 100, 45);
  const bottom = at(px, 100, 155);
  check("a gradient starts at the first colour", `${top.r > top.b}`, "true");
  check("a gradient ends at the second", `${bottom.b > bottom.r}`, "true");
}

{
  // A ring is empty inside its inner radius.
  const px = render(() => draw.ring(new Vector2(100, 100), 30, 60, 0, 360, GREEN));
  check("a ring is filled between its radii", at(px, 100, 55).toString(), GREEN.toString());
  check("a ring is empty inside", at(px, 100, 100).toString(), BLACK.toString());
}

{
  // A sector from 0 to 180 degrees is the half raylib measures clockwise from
  // the right, which is the lower half in screen coordinates.
  const px = render(() => draw.sector(new Vector2(100, 100), 50, 0, 180, GREEN));
  check("a sector fills its half", at(px, 100, 130).toString(), GREEN.toString());
  check("a sector leaves the other half", at(px, 100, 70).toString(), BLACK.toString());
}

{
  // An ellipse wider than it is tall.
  const px = render(() => draw.ellipse(new Vector2(100, 100), 70, 25, BLUE));
  check("an ellipse is wide", at(px, 160, 100).toString(), BLUE.toString());
  check("an ellipse is not tall", at(px, 100, 160).toString(), BLACK.toString());
}

{
  // Three sides is a triangle, and its centre is filled.
  const px = render(() => draw.poly(new Vector2(100, 100), 3, 60, 0, RED));
  check("a polygon of three sides fills", at(px, 100, 100).toString(), RED.toString());
}

{
  // A run of points, from the flat array raylib takes directly.
  const pts = new Float32Array([20, 100, 100, 100, 180, 100]);
  const px = render(() => draw.polyline(pts, WHITE));
  check("a polyline joins its points", at(px, 100, 100).toString(), WHITE.toString());
  check("a polyline is only a line", at(px, 100, 140).toString(), BLACK.toString());
}

{
  // Scissoring: nothing outside the rectangle, everything inside it.
  const px = render(() => {
    draw.clip(new Rectangle(0, 0, 100, 200), () => {
      draw.rect(new Rectangle(0, 0, 200, 200), RED);
    });
  });
  check("clipping keeps what is inside", at(px, 50, 100).toString(), RED.toString());
  check("clipping drops what is outside", at(px, 150, 100).toString(), BLACK.toString());
}

{
  // Additive blending is brighter where two draws overlap than either alone.
  const half = new Color(80, 0, 0, 255);
  const px = render(() => {
    draw.blend(1, () => {
      draw.rect(new Rectangle(40, 40, 80, 80), half);
      draw.rect(new Rectangle(80, 40, 80, 80), half);
    });
  });
  const alone = at(px, 50, 60).r;
  const both = at(px, 100, 60).r;
  check("additive blending adds", `${both > alone}`, "true");
}

{
  // Centred text sits either side of the point rather than starting at it.
  const px = render(() => {
    draw.textCentred("MMMM", new Vector2(100, 100), { size: 30, color: WHITE });
  });
  let left = 0;
  let right = 0;
  for (let y = 85; y < 115; y++) {
    for (let x = 0; x < 100; x++) if (at(px, x, y).rgba !== BLACK.rgba) left++;
    for (let x = 100; x < 200; x++) if (at(px, x, y).rgba !== BLACK.rgba) right++;
  }
  check("centred text has ink on both sides", `${left > 0 && right > 0}`, "true");
  check("centred text is balanced", `${Math.abs(left - right) < left}`, "true");
}

// ------------------------------------------------------- the texture wrappers

{
  // A texture drawn at a point, scaled, and with a source rectangle. The
  // source is where a sprite sheet is cut, and a negative width flips it.
  const img = Image.colour(20, 10, RED);
  img.drawRect(new Rectangle(0, 0, 10, 10), GREEN);
  const tex = Texture.fromImage(img);

  const plain = render(() => tex.draw(new Vector2(40, 40)));
  check("a texture draws at the point given", at(plain, 45, 45).toString(), GREEN.toString());
  check("a texture draws its whole width", at(plain, 55, 45).toString(), RED.toString());

  // 20 wide at scale 4 is 80 on screen, from x=40 to x=120, and the green half
  // is the first 40 of that.
  const scaled = render(() => tex.draw(new Vector2(40, 40), { scale: 4 }));
  check("a scaled texture is bigger", at(scaled, 60, 60).toString(), GREEN.toString());
  check("a scaled texture ends where it should", at(scaled, 100, 60).toString(), RED.toString());

  const cut = render(() => tex.draw(new Vector2(40, 40),
    { source: new Rectangle(10, 0, 10, 10), scale: 4 }));
  check("a source rectangle cuts the sheet", at(cut, 60, 60).toString(), RED.toString());

  // A negative source width is how a sprite faces the other way: the green
  // half was on the left and lands on the right.
  const flipped = render(() => tex.draw(new Vector2(40, 40),
    { source: new Rectangle(0, 0, -20, 10), scale: 4 }));
  check("a negative source width flips", at(flipped, 110, 60).toString(), GREEN.toString());

  tex.unload();
  img.unload();
}

{
  // A render target is stored bottom-up, and `Canvas.draw` flips it. Drawing a
  // canvas whose top half is red must put red at the top.
  const inner = Canvas.create(40, 40);
  inner.render(() => {
    draw.clear(BLUE);
    draw.rect(new Rectangle(0, 0, 40, 20), RED);
  });
  const px = render(() => inner.draw(new Rectangle(40, 40, 80, 80)));
  check("a canvas draws the right way up", at(px, 80, 50).toString(), RED.toString());
  check("a canvas keeps its lower half lower", at(px, 80, 110).toString(), BLUE.toString());
  inner.unload();
}

// ============================================================ three dimensions
//
// Everything above is the 2D wrappers, which is what this file covered first
// because it is where a marshalling mistake is easiest to see. What follows is
// the half that had no gate at all: meshes, collision, models, shaders through
// a render target, rlgl in immediate mode, and a skeleton with an animation on
// it.
//
// The pixel checks here are all on flat colour with no filtering and no
// lighting, for the same reason as above: a value that the GPU decides is a
// value that differs between two machines.

/// The same as `render`, through a 3D camera.
function render3d(camera: Camera3D, fn: () => void): Uint8Array {
  return render(() => camera.view(fn));
}

// A camera looking down -Z at the origin, with the window square, so a cube of
// side 2 at the origin covers a known part of it.
const eye = Camera3D.lookingAt(new Vector3(0, 0, 6), new Vector3(0, 0, 0), 45);

// ------------------------------------------------------------ the meshes

{
  const cube = Mesh.cube(2, 2, 2);
  // 24 and not 36: raylib's cube is indexed, so the eight corners are four
  // vertices each -- one per face they belong to, because the normals differ --
  // rather than six triangles' worth of unshared ones.
  check("a generated cube has 24 vertices", `${cube.vertexCount}`, "24");
  check("a generated cube has 12 triangles", `${cube.triangleCount}`, "12");
  const b = cube.bounds;
  check("a cube's bounds are its size",
        `${b.min.x},${b.min.y},${b.min.z},${b.max.x},${b.max.y},${b.max.z}`,
        "-1,-1,-1,1,1,1");
  cube.unload();

  const sphere = Mesh.sphere(1, 8, 8);
  check("a sphere is not empty", `${sphere.vertexCount > 0}`, "true");
  check("a sphere fits its radius",
        `${sphere.bounds.max.y <= 1.001 && sphere.bounds.max.y > 0.9}`, "true");
  sphere.unload();
}

// A mesh a program built, which before this had no member at all.
{
  const m = Mesh.build({
    positions: new Float32Array([-1, -1, 0, 1, -1, 0, 0, 1, 0]),
    normals: new Float32Array([0, 0, 1, 0, 0, 1, 0, 0, 1]),
    texcoords: new Float32Array([0, 1, 1, 1, 0.5, 0]),
  });
  check("a built mesh counts its vertices", `${m.vertexCount}`, "3");
  check("a built mesh with no indices is three vertices a triangle",
        `${m.triangleCount}`, "1");
  const b = m.bounds;
  // Fractions, because whole numbers cannot tell a truncated value from a
  // right one and the boundary these cross is `float` both ways.
  check("a built mesh keeps its positions",
        `${b.min.x},${b.max.y}`, "-1,1");
  m.unload();

  const indexed = Mesh.build({
    positions: new Float32Array([0, 0, 0, 1.5, 0, 0, 1.5, 2.5, 0, 0, 2.5, 0]),
    indices: new Uint16Array([0, 1, 2, 0, 2, 3]),
  });
  check("an indexed mesh counts its triangles", `${indexed.triangleCount}`, "2");
  check("an indexed mesh keeps a fractional position",
        `${indexed.bounds.max.x},${indexed.bounds.max.y}`, "1.5,2.5");
  indexed.unload();
}

// And the lengths that do not agree, each refused by name rather than read
// past on the GPU.
{
  const refusal = (fn: () => void): string => {
    try { fn(); return "no refusal"; } catch (e) { return (e as Error).message; }
  };
  check("a mesh with two floats a vertex is refused",
        refusal(() => Mesh.build({ positions: new Float32Array([0, 0, 1, 1]) })),
        "a mesh needs three floats per vertex position");
  check("a normal per two vertices is refused",
        refusal(() => Mesh.build({
          positions: new Float32Array([0, 0, 0, 1, 1, 1, 2, 2, 2]),
          normals: new Float32Array([0, 0, 1]),
        })),
        "a mesh needs three floats per vertex normal");
  check("two indices a triangle is refused",
        refusal(() => Mesh.build({
          positions: new Float32Array([0, 0, 0, 1, 1, 1, 2, 2, 2]),
          indices: new Uint16Array([0, 1]),
        })),
        "a mesh needs three indices per triangle");
  check("a material map out of range is refused",
        refusal(() => Material.default().setColour(99, RED)),
        "that material map is out of range");
}

// ---------------------------------------------------------- the collisions

{
  check("spheres that overlap collide",
        `${collide3d.spheres(new Vector3(0, 0, 0), 1, new Vector3(1.5, 0, 0), 1)}`,
        "true");
  check("spheres that do not, do not",
        `${collide3d.spheres(new Vector3(0, 0, 0), 1, new Vector3(2.5, 0, 0), 1)}`,
        "false");

  const unit = new BoundingBox(new Vector3(-1, -1, -1), new Vector3(1, 1, 1));
  const near = new BoundingBox(new Vector3(0.5, 0, 0), new Vector3(2, 1, 1));
  const far = new BoundingBox(new Vector3(3, 0, 0), new Vector3(4, 1, 1));
  check("boxes that overlap collide", `${collide3d.boxes(unit, near)}`, "true");
  check("boxes that do not, do not", `${collide3d.boxes(unit, far)}`, "false");
  check("a box and a sphere touching collide",
        `${collide3d.boxSphere(unit, new Vector3(1.5, 0, 0), 0.75)}`, "true");
  check("a box and a sphere apart do not",
        `${collide3d.boxSphere(unit, new Vector3(3, 0, 0), 0.75)}`, "false");

  // A ray down the -Z axis from z = 5, at a sphere of radius 1 at the origin:
  // it enters at z = 1, which is four along.
  const down = new Ray(new Vector3(0, 0, 5), new Vector3(0, 0, -1));
  const hit = collide3d.raySphere(down, new Vector3(0, 0, 0), 1);
  check("a ray hits the sphere in front of it", `${hit.hit}`, "true");
  check("and says how far along", hit.distance.toFixed(3), "4.000");
  check("and where", `${hit.point.z.toFixed(3)}`, "1.000");
  check("and which way the surface faces there", `${hit.normal.z.toFixed(3)}`, "1.000");

  const missed = collide3d.raySphere(down, new Vector3(4, 0, 0), 1);
  check("a ray past the sphere misses", `${missed.hit}`, "false");

  const box = collide3d.rayBox(down, unit);
  check("a ray hits the box in front of it", `${box.hit}`, "true");
  check("and enters at its near face", box.distance.toFixed(3), "4.000");

  // A triangle in the z = 0 plane, which the same ray passes through.
  const tri = collide3d.rayTriangle(down, new Vector3(-1, -1, 0),
                                    new Vector3(1, -1, 0), new Vector3(0, 1, 0));
  check("a ray hits the triangle", `${tri.hit}`, "true");
  check("five along", tri.distance.toFixed(3), "5.000");

  const quad = collide3d.rayQuad(down, new Vector3(-1, 1, 0), new Vector3(1, 1, 0),
                                 new Vector3(1, -1, 0), new Vector3(-1, -1, 0));
  check("a ray hits the quad", `${quad.hit}`, "true");
}

// A ray against a generated heightmap, which is what puts something on the
// ground. The image is what `GenMeshHeightmap` reads, so the two have to agree
// about which pixel is under a point.
{
  const image = Image.checked(16, 16, 4, 4, new Color(0, 0, 0, 255),
                              new Color(255, 255, 255, 255));
  const pixels = image.pixels;
  const size = new Vector3(8, 2.5, 8);
  const land = Mesh.heightmap(image, size);
  check("a heightmap is one quad per pixel",
        `${land.triangleCount}`, `${15 * 15 * 2}`);
  check("a heightmap is as tall as it was told",
        `${land.bounds.max.y.toFixed(2)}`, "2.50");

  // Straight down through the middle of the pixel at (2, 2), which the check
  // pattern makes white, so the ground there is the full height.
  const at = new Vector3((2 * size.x) / 15, 0, (2 * size.z) / 15);
  const white = pixels[(2 * 16 + 2) * 4]! === 255;
  const cast = collide3d.rayMesh(
    new Ray(new Vector3(at.x, 6, at.z), new Vector3(0, -1, 0)),
    land, Matrix.identity());
  check("a ray finds the ground", `${cast.hit}`, "true");
  check("where the image says it is",
        `${cast.point.y.toFixed(2)}`, white ? "2.50" : "0.00");
  land.unload();
  image.unload();
}

// ------------------------------------------------------------- the models

{
  const model = Model.fromMesh(Mesh.cube(2, 2, 2));
  const px = render3d(eye, () => model.draw(new Vector3(0, 0, 0), { tint: RED }));
  // The default material is a 1x1 white texture and the default shader is
  // unlit, so the face is exactly the tint. That is what makes this check the
  // same on every machine.
  check("a model draws in its tint", at(px, 100, 100).toString(), RED.toString());
  check("and not outside itself", at(px, 4, 4).toString(), BLACK.toString());

  // A cube of side 2 whose near face is five from a 45-degree camera covers
  // 2/(2*5*tan(22.5)) of a 200-pixel window, which is 96.6. Within a pixel
  // rather than exactly, because unlike the axis-aligned rectangles above this
  // edge lands wherever the projection puts it and the fill rule decides the
  // last row.
  let tall = 0;
  for (let y = 0; y < H; y++) if (at(px, 100, y).r > 100) tall++;
  check("a cube of side 2 at 6 is 96 pixels tall",
        `${tall >= 95 && tall <= 98}`, "true");

  const moved = render3d(eye, () => model.draw(new Vector3(1.5, 0, 0), { tint: RED }));
  check("a model moved right is right of centre",
        `${at(moved, 100, 100).toString() === BLACK.toString()}`, "true");
  check("and is where it was moved to",
        `${at(moved, 150, 100).r > 100}`, "true");

  const wires = render3d(eye, () =>
    model.drawWires(new Vector3(0, 0, 0), { tint: GREEN }));
  check("wires are hollow", at(wires, 100, 100).toString(), BLACK.toString());
  check("and have edges", `${countNot(wires, BLACK) > 100}`, "true");

  model.unload();
}

// The primitives, which belong to no object and so are easy to leave untested.
{
  const px = render3d(eye, () => {
    draw3d.sphere(new Vector3(0, 0, 0), 1, GREEN, 16, 16);
  });
  check("a sphere is drawn", at(px, 100, 100).toString(), GREEN.toString());
  check("and is round", at(px, 100, 20).toString(), BLACK.toString());

  const line = render3d(eye, () => {
    draw3d.line(new Vector3(-2, 0, 0), new Vector3(2, 0, 0), BLUE);
  });
  check("a 3D line is drawn", at(line, 100, 100).toString(), BLUE.toString());
  check("and is a line", at(line, 100, 90).toString(), BLACK.toString());
}

// ------------------------------------------------------ shaders and targets

// A render target read by a shader, which is the whole post-processing path
// and had no check at all. The shader swaps two channels rather than scaling
// one, because a scale is a rounding the GPU decides and a swap is not.
{
  const swap = Shader.fromSource("", `#version 330
in vec2 fragTexCoord;
in vec4 fragColor;
uniform sampler2D texture0;
uniform vec4 colDiffuse;
out vec4 finalColor;
void main()
{
    vec4 t = texture(texture0, fragTexCoord);
    finalColor = vec4(t.b, t.g, t.r, t.a)*colDiffuse*fragColor;
}
`);
  const inner = Canvas.create(W, H);
  inner.render(() => {
    draw.clear(BLACK);
    draw.rect(new Rectangle(0, 0, W, H / 2), RED);
  });
  const px = render(() => {
    swap.use(() => inner.draw(new Rectangle(0, 0, W, H)));
  });
  check("a shader over a canvas ran",
        `${at(px, 100, 50).b},${at(px, 100, 50).r}`, `${RED.r},${RED.b}`);
  check("and left the rest of the frame alone",
        at(px, 100, 150).toString(), BLACK.toString());
  inner.unload();
  swap.unload();

  // A shader that does not compile answers a zero id, which the generated
  // wrapper refuses by naming the call.
  let refused = "no refusal";
  try {
    Shader.fromSource("", "#version 330\nthis is not glsl\n");
  } catch (e) {
    refused = (e as Error).message;
  }
  check("a shader that does not compile is refused",
        refused, "LoadShaderFromMemory failed");

  // A shader that compiles and does not **link** is the dangerous one: raylib
  // answers rlgl's own default rather than a zero id, so the wrapper's check
  // passes and the program draws with a shader that is not its own. There is
  // no error, no zero, and no difference in the picture except that the whole
  // effect is missing.
  let fell = "no refusal";
  try {
    // Both halves compile and neither is a program, because a fragment shader
    // with no `main` has nothing to link against.
    Shader.fromSource("#version 330\nvoid main() { gl_Position = vec4(0); }\n",
                      "#version 330\nvoid notMain() { }\n");
  } catch (e) {
    fell = (e as Error).message.slice(0, 34);
  }
  check("and one that does not link is not raylib's default in disguise",
        fell, "the shader did not compile or link");
}

// The uniform setters, checked through what they change rather than by asking
// the driver: a `vec3` written into the wrong three floats still sets.
{
  const tinted = Shader.fromSource("", `#version 330
in vec2 fragTexCoord;
in vec4 fragColor;
uniform sampler2D texture0;
uniform vec4 colDiffuse;
uniform vec3 pick;
uniform float gate;
uniform mat4 place;
out vec4 finalColor;
void main()
{
    // Each of the three is read for one channel, so a value that landed in the
    // wrong slot shows as the wrong colour rather than as nothing.
    finalColor = vec4(pick.z, gate, place[3][0], 1.0);
}
`);
  tinted.setVec3(tinted.location("pick"), 0, 0, 1);
  tinted.setFloat(tinted.location("gate"), 0);
  tinted.setMatrix(tinted.location("place"),
                   Matrix.translate(new Vector3(1, 0, 0)));
  const px = render(() => tinted.use(() => draw.rect(new Rectangle(0, 0, W, H), WHITE)));
  check("a vec3, a float and a matrix all arrive",
        `${at(px, 100, 100).r},${at(px, 100, 100).g},${at(px, 100, 100).b}`,
        "255,0,255");
  tinted.unload();
}

// -------------------------------------------------------------------- rlgl

// Immediate mode, checked by area: a right triangle of known legs covers half
// their product, and nothing decides that but the rasteriser's fill rule.
{
  const px = render(() => {
    gl.texture = null;
    gl.triangles(() => {
      gl.colour(GREEN);
      gl.vertexAt(20, 120, 0);
      gl.vertexAt(140, 120, 0);
      gl.vertexAt(20, 20, 0);
    });
  });
  check("an rlgl triangle covers half its legs",
        `${countNot(px, BLACK)}`, `${(120 * 100) / 2}`);
  check("and is the colour it was given", at(px, 30, 110).toString(), GREEN.toString());

  // The matrix stack, which has to leave nothing behind: the second square is
  // drawn with the same coordinates as the first and lands somewhere else only
  // because of the translate, and the third lands back at the first.
  const stacked = render(() => {
    gl.texture = null;
    const square = (): void => {
      gl.quads(() => {
        gl.colour(BLUE);
        gl.vertexAt(0, 0, 0);
        gl.vertexAt(0, 20, 0);
        gl.vertexAt(20, 20, 0);
        gl.vertexAt(20, 0, 0);
      });
    };
    gl.push(() => { gl.translate(new Vector3(10, 10, 0)); square(); });
    gl.push(() => { gl.translate(new Vector3(100, 100, 0)); square(); });
    gl.push(() => { gl.translate(new Vector3(10, 10, 0)); square(); });
  });
  check("a pushed translate applies", at(stacked, 15, 15).toString(), BLUE.toString());
  check("and another one elsewhere", at(stacked, 105, 105).toString(), BLUE.toString());
  // Where the third square would be if the second push had leaked: past the
  // far corner of the second, which is at 120.
  check("and a popped one does not accumulate",
        at(stacked, 125, 125).toString(), BLACK.toString());
  check("three squares of 400", `${countNot(stacked, BLACK)}`, "800");
}

// A scissor, which is the state pair most likely to leave something clipped.
{
  const px = render(() => {
    gl.clip(new Rectangle(0, 0, 100, 200), () => {
      draw.rect(new Rectangle(0, 0, 200, 200), RED);
    });
    draw.rect(new Rectangle(150, 150, 40, 40), GREEN);
  });
  check("a clip clips", at(px, 120, 100).toString(), BLACK.toString());
  check("and not what it covers", at(px, 50, 100).toString(), RED.toString());
  check("and lets go afterwards", at(px, 170, 170).toString(), GREEN.toString());
}

// ------------------------------------------------ a skeleton and an animation

// The whole of the animation path, over a model written by
// `examples/gfx/rig.ts` rather than a binary in the repository.
{
  const path = `${tmpdir()}/tsllvm-golden.iqm`;
  const bytes = iqm(worm({ bones: 5, sides: 10, rings: 13, height: 3 }));
  const fd = openSync(path, "w");
  writeSync(fd, bytes, 0, bytes.length);
  closeSync(fd);

  const model = Model.load(path);
  check("a rigged model loads", `${model.meshCount}`, "1");
  check("with its skeleton", `${model.boneCount}`, "5");
  check("and its bones named", model.boneName(2), "spine2");
  check("every bone a root", `${model.boneParent(3)}`, "-1");

  const anims = Animation.load(path);
  check("both animations load", `${anims.length}`, "2");
  check("named", `${anims[0]!.name},${anims[1]!.name}`, "wave,coil");
  const wave = anims[0]!;
  const coil = anims[1]!;
  check("with their frames", `${wave.frameCount}`, "24");
  check("and a bone each", `${wave.boneCount}`, `${model.boneCount}`);
  check("and it fits the model", `${wave.fits(model)}`, "true");

  // The playhead is seconds in and frames out, and a frame is a fraction. This
  // is the check that a `number` here is a double: at 30 frames a second a
  // quarter of a second is 7.5 frames, and 7 is what an integer would answer.
  wave.frame = 0;
  wave.fps = 30;
  wave.step(model, 0.25);
  check("a quarter second at 30 fps is seven and a half frames",
        `${wave.frame}`, "7.5");
  wave.step(model, 0.25);
  check("and half a second is fifteen", `${wave.frame}`, "15");
  // And it wraps rather than growing without bound.
  wave.step(model, 1);
  check("a playhead past the end wraps", `${wave.frame}`, "21");
  check("a duration is its frames over its rate", `${wave.duration}`, "0.8");

  // A pose at a fraction is between the poses either side, which is the only
  // thing that makes a 24-frame animation smooth at 60 frames a second.
  const tip = model.boneCount - 1;
  wave.pose(model, 3);
  const a = model.boneMatrix(tip).m12;
  wave.pose(model, 4);
  const b = model.boneMatrix(tip).m12;
  wave.pose(model, 3.5);
  const half = model.boneMatrix(tip).m12;
  check("two whole frames differ", `${Math.abs(a - b) > 0.05}`, "true");
  check("and the fraction between them is between them",
        `${(half > Math.min(a, b) && half < Math.max(a, b))}`, "true");

  // The bind pose is the identity for the root, and not for the tip once posed.
  check("a posed tip has left its bind pose",
        `${Math.abs(model.boneMatrix(tip).m12) > 0.05}`, "true");

  // Blending: none of the other animation is this one on its own, all of it is
  // the other on its own, and the two are not the same pose to begin with.
  wave.frame = 5;
  coil.frame = 5;
  wave.blend(model, coil, 0);
  const pureWave = model.boneMatrix(tip).m0;
  wave.blend(model, coil, 1);
  const pureCoil = model.boneMatrix(tip).m0;
  wave.pose(model, 5);
  const alone = model.boneMatrix(tip).m0;
  check("blending none of the other in is this animation alone",
        `${Math.abs(pureWave - alone) < 1e-5}`, "true");
  check("and the two ends of the blend differ",
        `${Math.abs(pureWave - pureCoil) > 0.01}`, "true");

  // Drawn. Without a skinning shader the vertices stay in the bind pose
  // however far the skeleton has moved, which is the trap `Shader.skinning`
  // exists for, so this checks the shader is doing the moving.
  const skin = Shader.skinning();
  // The image is this side's and the texture is the model's from here on, so
  // one is given back now and the other with the model.
  const white = Image.colour(4, 4, WHITE);
  model.setTexture(0, MaterialMapIndex.MATERIAL_MAP_ALBEDO, Texture.fromImage(white));
  white.unload();
  model.material(0).shader = skin;
  const far = Camera3D.lookingAt(new Vector3(0, 1.5, 7), new Vector3(0, 1.5, 0), 45);

  const extent = (px: Uint8Array): number => {
    let lo = W;
    let hi = -1;
    for (let y = 0; y < H; y++) {
      for (let x = 0; x < W; x++) {
        if (at(px, x, y).r > 40) { if (x < lo) lo = x; if (x > hi) hi = x; }
      }
    }
    return hi - lo;
  };

  wave.pose(model, 0);
  const straight = extent(render3d(far, () => model.draw(new Vector3(0, 0, 0))));
  wave.pose(model, 6);
  const bent = extent(render3d(far, () => model.draw(new Vector3(0, 0, 0))));
  check("a skinned model is drawn", `${straight > 10}`, "true");
  check("and the skeleton moves its vertices", `${straight !== bent}`, "true");

  // Which way the triangles face, from the driver rather than from a guess:
  // a winding written backwards is a model that is solid from inside and
  // invisible from outside, and backface culling makes that silent.
  const facing = Shader.skinning(`#version 330
out vec4 finalColor;
void main() { finalColor = gl_FrontFacing ? vec4(0, 1, 0, 1) : vec4(1, 0, 0, 1); }
`);
  model.material(0).shader = facing;
  const sides = render3d(far, () => model.draw(new Vector3(0, 0, 0)));
  let front = 0;
  let back = 0;
  for (let i = 0; i < sides.length; i += 4) {
    if (sides[i + 1]! > 128) front++;
    if (sides[i]! > 128) back++;
  }
  check("every visible triangle faces the camera", `${front > 100 && back === 0}`, "true");

  wave.unload();
  coil.unload();
  model.unload();
}

// Stereo, which needs no headset: raylib's VR mode is a pair of projections
// and a viewport each, so what it draws on an ordinary display is the
// side-by-side image, and one object drawn once has to appear in both halves.
{
  const vr = VrStereo.forDevice(VrStereo.hmd());
  check("a stereo config has an eye each",
        `${vr.projection.length},${vr.viewOffset.length}`, "2,2");
  const model = Model.fromMesh(Mesh.cube(1, 1, 1));
  const px = render(() => {
    vr.render(() => eye.view(() => model.draw(new Vector3(0, 0, 0), { tint: RED })));
  });
  let left = 0;
  let right = 0;
  for (let y = 0; y < H; y++) {
    for (let x = 0; x < W; x++) {
      if (at(px, x, y).r > 100) { if (x < W / 2) left++; else right++; }
    }
  }
  check("one object drawn once appears in the left eye", `${left > 20}`, "true");
  check("and in the right", `${right > 20}`, "true");
  // The two eyes see the same object from the same distance, so the areas
  // match; what differs is where in each half it sits.
  check("and covers the same area in both", `${left}`, `${right}`);
  model.unload();
  vr.unload();
}

// ============================================================== the pixels
//
// `Image` is the half of textures that happens in ordinary memory, so none of
// what follows is a GPU decision: every one of these is exact, and a chain of
// them is what a program building a texture at run time actually writes.

/// One pixel of an image's own bytes, which are RGBA whatever its format.
function pixel(px: Uint8Array, w: number, x: number, y: number): Color {
  const i = (y * w + x) * 4;
  return new Color(px[i]!, px[i + 1]!, px[i + 2]!, px[i + 3]!);
}

{
  const img = Image.colour(8, 8, RED);
  check("a generated image is its size", `${img.width}x${img.height}`, "8x8");
  check("and its colour", pixel(img.pixels, 8, 3, 3).toString(), RED.toString());

  // Two-pixel squares, not two squares: the arguments are the size of one
  // square and the name raylib gives them says the opposite.
  const checked = Image.checked(8, 8, 2, 2, RED, GREEN);
  check("a check pattern starts with the first colour",
        pixel(checked.pixels, 8, 1, 1).toString(), RED.toString());
  check("and alternates every two pixels",
        pixel(checked.pixels, 8, 3, 1).toString(), GREEN.toString());
  check("and is back after four",
        pixel(checked.pixels, 8, 5, 1).toString(), RED.toString());
  checked.unload();

  const grad = Image.gradient(8, 8, RED, BLUE, "vertical");
  const gpx = grad.pixels;
  check("a vertical gradient starts at the first colour",
        `${pixel(gpx, 8, 4, 0).r > 200 && pixel(gpx, 8, 4, 0).b < 60}`, "true");
  check("and ends at the second",
        `${pixel(gpx, 8, 4, 7).b > 200 && pixel(gpx, 8, 4, 7).r < 60}`, "true");
  grad.unload();

  // The chain, in place and returning itself, which is the whole reason these
  // are methods rather than free functions.
  img.resizeNearest(4, 4).tint(new Color(128, 255, 255, 255));
  check("resized nearest", `${img.width}x${img.height}`, "4x4");
  check("and tinted, which multiplies",
        `${pixel(img.pixels, 4, 1, 1).r}`, `${Math.round((230 * 128) / 255)}`);
  img.grayscale();
  const grey = pixel(img.pixels, 4, 1, 1);
  check("grayscale leaves the three channels equal",
        `${grey.r === grey.g && grey.g === grey.b}`, "true");
  img.invert();
  check("and inverting it is the complement",
        `${pixel(img.pixels, 4, 1, 1).r}`, `${255 - grey.r}`);
  img.unload();
}

// The asymmetric ones, where getting an axis backwards is the mistake.
{
  const img = Image.colour(8, 4, BLACK);
  img.drawRect(new Rectangle(0, 0, 2, 1), RED);
  check("an image draws where it is told",
        pixel(img.pixels, 8, 1, 0).toString(), RED.toString());
  check("and not a row lower", pixel(img.pixels, 8, 1, 1).toString(), BLACK.toString());

  img.flipH();
  check("flipped horizontally the mark is on the right",
        pixel(img.pixels, 8, 6, 0).toString(), RED.toString());
  check("and no longer on the left",
        pixel(img.pixels, 8, 1, 0).toString(), BLACK.toString());
  img.flipV();
  check("flipped vertically it is on the bottom row",
        pixel(img.pixels, 8, 6, 3).toString(), RED.toString());

  // A crop that is not square, so a width and height swapped is visible.
  img.crop(new Rectangle(4, 2, 4, 2));
  check("a crop takes the rectangle given", `${img.width}x${img.height}`, "4x2");
  check("and keeps what was inside it",
        pixel(img.pixels, 4, 2, 1).toString(), RED.toString());
  img.unload();
}

{
  const img = Image.colour(4, 4, RED);
  img.replaceColour(RED, GREEN);
  check("a colour replaced is replaced",
        pixel(img.pixels, 4, 0, 0).toString(), GREEN.toString());

  // `alphaClear` fills in what is already transparent rather than making
  // anything so, which is the opposite of what its name reads as. An opaque
  // image is untouched by it, and a transparent one is filled.
  img.alphaClear(BLUE, 0.5);
  check("alphaClear leaves an opaque pixel alone",
        pixel(img.pixels, 4, 0, 0).toString(), GREEN.toString());
  const clear = Image.colour(4, 4, BLANK);
  clear.alphaClear(BLUE, 0.5);
  check("and fills a transparent one in",
        pixel(clear.pixels, 4, 0, 0).toString(), BLUE.toString());
  clear.unload();

  // A round trip through a file format, in memory, which is the path a
  // program sending an image somewhere takes.
  const source = Image.checked(8, 8, 2, 2, RED, BLUE);
  const png = source.encode(".png");
  check("an image encodes to something", `${png.length > 8}`, "true");
  check("with a PNG signature", `${png[1]},${png[2]},${png[3]}`, "80,78,71");
  const back = Image.fromMemory(".png", png);
  check("and decodes to the same size", `${back.width}x${back.height}`, "8x8");
  check("and the same pixels",
        pixel(back.pixels, 8, 1, 1).toString(), RED.toString());
  back.unload();
  source.unload();
  img.unload();
}

// ================================================================ the audio
//
// A `Wave` is samples in ordinary memory and needs no device, so the decoding
// is checked always. Everything below it needs one, and a machine without an
// audio device skips rather than fails, for the reason the display guard in
// `golden.sh` gives.

{
  const samples = new Int16Array(1000);
  for (let i = 0; i < samples.length; i++) {
    samples[i] = Math.round(Math.sin((i / 40) * Math.PI * 2) * 20000);
  }
  const w = Wave.fromMemory(".wav", wav(samples, 22050, 1));
  check("a wave written here decodes", `${w.frameCount}`, "1000");
  check("at the rate it was written", `${w.sampleRate}`, "22050");
  check("with the channels it was written", `${w.channels}`, "1");
  // Back out as floats in [-1, 1], which is the other direction of the same
  // marshalling: 20000 of 32767 is 0.61.
  const back = w.samples;
  check("and its samples come back as floats",
        `${back.length}`, "1000");
  check("scaled into minus one to one",
        `${Math.abs(back[10]! - samples[10]! / 32767) < 1e-3}`, "true");

  const stereo = Wave.fromMemory(".wav", wav(new Int16Array(400), 44100, 2));
  check("a stereo wave is half as many frames as samples",
        `${stereo.frameCount}`, "200");
  stereo.unload();
  w.unload();
}

{
  let device = "";
  try {
    audio.open();
  } catch (e) {
    device = (e as Error).message;
  }
  if (device !== "") {
    console.log(`      no audio device, skipping the rest: ${device}`);
  } else {
    const samples = new Int16Array(2205);
    for (let i = 0; i < samples.length; i++) {
      samples[i] = Math.round(Math.sin((i / 50) * Math.PI * 2) * 12000);
    }
    const w = Wave.fromMemory(".wav", wav(samples, 22050, 1));
    const sound = w.toSound();
    // Not 2205: `LoadSoundFromWave` resamples to whatever the device runs at,
    // so the frame count is the device's and not the file's. What survives is
    // the duration, which is what a program actually asks about.
    check("a sound loads from a wave", `${sound.frameCount > 0}`, "true");
    check("and lasts as long as the wave did",
          `${Math.abs(sound.frameCount / 48000 - 0.1) < 0.02
             || Math.abs(sound.frameCount / 44100 - 0.1) < 0.02}`, "true");
    check("and is not playing before it is played", `${sound.playing}`, "false");
    sound.play({ volume: 0 });
    check("and is playing after", `${sound.playing}`, "true");
    sound.stop();
    check("and stops", `${sound.playing}`, "false");

    // An alias shares the samples and has its own voice, which is what plays
    // the same footstep six times at once without six copies of it. Unloading
    // it must give back the voice and not the samples: this whole block
    // aborting on a double free is what says it did.
    const other = sound.alias();
    check("an alias is the same length", `${other.frameCount}`, `${sound.frameCount}`);
    check("and knows it shares its samples", `${other.shared}`, "true");
    check("where the sound it came from does not", `${sound.shared}`, "false");
    other.unload();

    // The stream, which is the pull-shaped replacement for the audio callback
    // this binding refuses. Silence, because a gate should not make a noise.
    const s = Stream.create(22050, 16, 1);
    check("a stream is not playing before it is", `${s.playing}`, "false");
    s.play();
    check("and is after", `${s.playing}`, "true");
    const chunk = new Int16Array(512);
    s.write(new Uint8Array(chunk.buffer, chunk.byteOffset, chunk.length * 2),
            chunk.length);
    check("and takes a chunk without complaining", `${s.playing}`, "true");
    s.stop();
    s.unload();

    // Music, which is decoded as it plays and needs `update` every frame.
    const music = Music.fromMemory(".wav", wav(samples, 22050, 1));
    check("music knows how long it is", `${music.length.toFixed(1)}`, "0.1");
    music.play({ volume: 0 });
    music.update();
    check("and plays", `${music.playing}`, "true");
    music.stop();
    music.unload();

    sound.unload();
    w.unload();
    audio.close();
  }
}

// ------------------------------------------------------------- the ui text

// A text field's buffer is bytes raygui edits in place, and the encoding is
// this side's. A round trip through it is what every UI program depends on.
{
  const b = new TextBuffer(32, "hello");
  check("a buffer keeps what it was given", b.text, "hello");
  b.text = "sphinx";
  check("a buffer replaces cleanly", b.text, "sphinx");
  b.text = "é\u00e8\u00ea";
  check("a buffer round trips utf-8", b.text, "\u00e9\u00e8\u00ea");
  b.clear();
  check("a cleared buffer is empty", `${b.text.length}`, "0");
  // Longer than it holds: truncated to the capacity with room for the NUL,
  // rather than writing past the end of somebody else's memory.
  b.text = "0123456789012345678901234567890123456789";
  check("a buffer stops at its capacity", `${b.text.length < 32}`, "true");
}

canvas.unload();
window.close();

console.log(failures === 0 ? "\ngolden: ok" : `\ngolden: ${failures} failed`);
if (failures > 0) process.exit(1);
