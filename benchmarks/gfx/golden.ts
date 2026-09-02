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
