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

import {
  window, draw, Canvas, Image, Texture, Camera, Font, TextBuffer,
  Vector2, Rectangle, Color, Matrix, Vector3,
  RED, GREEN, BLUE, WHITE, BLACK, BLANK,
} from "tsllvm:gfx";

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
