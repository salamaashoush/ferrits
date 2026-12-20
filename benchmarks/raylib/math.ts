// The maths, checked against what it should answer.
//
// `lib/@ferrits/math/` holds the shared math that every graphics program
// touches and that no picture would obviously catch: a transposed
// matrix still renders, just wrongly, and a quaternion multiply with two terms
// swapped is a model that leans. It is a port of raymath rather than a binding
// to it -- raymath is `static inline` in C, so there is nothing to call -- and
// a port is exactly what needs checking.
//
// Values here are computed by hand or are identities that hold for any correct
// implementation. It needs no window and no GPU, so the gate runs it wherever
// it runs at all.
//
//     ferrits run benchmarks/raylib/math.ts

import { Vector2, Vector3, Vector4, Matrix, Rectangle, clamp, lerp, normalize, remap, wrap, DEG2RAD, RAD2DEG } from "@ferrits/math/linear";
import { Color, RED, WHITE, BLACK } from "@ferrits/math/colors";

let failures = 0;

function check(name: string, got: string, want: string): void {
  const ok = got === want;
  if (!ok) failures++;
  console.log(`${ok ? "ok  " : "FAIL"}  ${name}${ok ? "" : `: ${got} != ${want}`}`);
}

/// Floating point, to six places, which is more than a `float` carries and
/// less than an accumulated rounding error.
function near(a: number, b: number): boolean {
  return Math.abs(a - b) < 1e-6;
}

function v2(name: string, got: Vector2, x: number, y: number): void {
  check(name, `${near(got.x, x) && near(got.y, y)}`, "true");
}

function v3(name: string, got: Vector3, x: number, y: number, z: number): void {
  const ok = near(got.x, x) && near(got.y, y) && near(got.z, z);
  if (!ok) console.log(`      got (${got.x}, ${got.y}, ${got.z}) want (${x}, ${y}, ${z})`);
  check(name, `${ok}`, "true");
}

// ------------------------------------------------------------------ Vector2

{
  const a = new Vector2(3, 4);
  const b = new Vector2(1, 2);
  v2("add", a.add(b), 4, 6);
  v2("subtract", a.subtract(b), 2, 2);
  v2("multiply", a.multiply(b), 3, 8);
  v2("divide", a.divide(b), 3, 2);
  v2("scale", a.scale(2), 6, 8);
  v2("negate", a.negate(), -3, -4);
  v2("addValue", a.addValue(1), 4, 5);

  check("length of (3,4)", `${a.length}`, "5");
  check("lengthSqr of (3,4)", `${a.lengthSqr}`, "25");
  check("dot", `${a.dot(b)}`, "11");
  // The z of the 3D cross product: positive turns one way, negative the other.
  check("cross", `${a.cross(b)}`, "2");
  check("distance", `${new Vector2(0, 0).distance(a)}`, "5");
  check("distanceSqr", `${new Vector2(0, 0).distanceSqr(a)}`, "25");

  v2("normalize of (3,4)", a.normalize(), 0.6, 0.8);
  v2("normalize of zero is zero", new Vector2(0, 0).normalize(), 0, 0);

  // Anticlockwise in maths, which on a screen with y downward looks clockwise.
  v2("rotate (1,0) by a quarter turn", new Vector2(1, 0).rotate(Math.PI / 2), 0, 1);
  v2("rotate (0,1) by a quarter turn", new Vector2(0, 1).rotate(Math.PI / 2), -1, 0);
  check("angle of (0,1)", `${near(new Vector2(0, 1).angle(), Math.PI / 2)}`, "true");
  check("angleTo", `${near(new Vector2(0, 0).angleTo(new Vector2(0, 1)), Math.PI / 2)}`, "true");
  v2("fromAngle(0)", Vector2.fromAngle(0), 1, 0);
  v2("fromAngle(pi/2)", Vector2.fromAngle(Math.PI / 2), 0, 1);

  v2("lerp halfway", new Vector2(0, 0).lerp(new Vector2(10, 20), 0.5), 5, 10);
  v2("perpendicular of (1,0)", new Vector2(1, 0).perpendicular(), 0, 1);

  // Straight down, off a floor whose normal points up: straight up.
  v2("reflect off a floor", new Vector2(0, 1).reflect(new Vector2(0, -1)), 0, -1);

  v2("moveTowards part of the way",
     new Vector2(0, 0).moveTowards(new Vector2(10, 0), 3), 3, 0);
  v2("moveTowards does not overshoot",
     new Vector2(0, 0).moveTowards(new Vector2(10, 0), 30), 10, 0);

  v2("clampLength caps", new Vector2(30, 40).clampLength(0, 5), 3, 4);
  v2("clampLength raises", new Vector2(0.3, 0.4).clampLength(5, 100), 3, 4);
  v2("clampLength leaves what fits", new Vector2(3, 4).clampLength(1, 10), 3, 4);

  check("equals", `${a.equals(new Vector2(3, 4))}`, "true");
  check("clone is a copy", `${a.clone().x === 3 && a.clone() !== a}`, "true");
  check("toString", a.toString(), "(3, 4)");

  // Chaining is what this class exists for.
  v2("chained", new Vector2(1, 2).add(new Vector2(3, 4)).scale(0.5), 2, 3);
}

// ------------------------------------------------------------------ Vector3

{
  const x = new Vector3(1, 0, 0);
  const y = new Vector3(0, 1, 0);
  v3("cross of x and y is z", x.cross(y), 0, 0, 1);
  v3("cross of y and x is minus z", y.cross(x), 0, 0, -1);
  check("dot of perpendiculars", `${x.dot(y)}`, "0");
  check("length of (1,2,2)", `${new Vector3(1, 2, 2).length}`, "3");
  v3("normalize", new Vector3(0, 0, 5).normalize(), 0, 0, 1);
  v3("add", x.add(y), 1, 1, 0);
  v3("scale", new Vector3(1, 2, 3).scale(2), 2, 4, 6);
  v3("lerp halfway", x.lerp(y, 0.5), 0.5, 0.5, 0);
  check("distance", `${new Vector3(0, 0, 0).distance(new Vector3(2, 3, 6))}`, "7");
  v3("reflect off a floor",
     new Vector3(0, -1, 0).reflect(new Vector3(0, 1, 0)), 0, 1, 0);
  v3("moveTowards", new Vector3(0, 0, 0).moveTowards(new Vector3(0, 0, 10), 4), 0, 0, 4);
  v3("up is up", Vector3.up(), 0, 1, 0);

  // Through a translation, which is the field order `Matrix` has to get right.
  v3("transform by a translation",
     new Vector3(1, 1, 1).transform(Matrix.translate(new Vector3(3, 5, 7))), 4, 6, 8);
  v3("transform by a scaling",
     new Vector3(1, 2, 3).transform(Matrix.scaling(new Vector3(2, 2, 2))), 2, 4, 6);

  // A quarter turn about z takes x to y.
  const q = Vector4.fromAxisAngle(new Vector3(0, 0, 1), Math.PI / 2);
  v3("rotate x about z by a quarter turn", x.rotateByQuaternion(q), 0, 1, 0);
  v3("rotate y about z by a quarter turn", y.rotateByQuaternion(q), -1, 0, 0);
}

// -------------------------------------------------------- Vector4 and Matrix

{
  const id = Vector4.identity();
  check("the identity quaternion is w=1", `${id.x},${id.y},${id.z},${id.w}`, "0,0,0,1");

  const q = Vector4.fromAxisAngle(new Vector3(0, 0, 1), Math.PI / 2);
  check("a quarter turn is a unit quaternion", `${near(q.length, 1)}`, "true");

  // A quaternion times its own inverse is the identity.
  const back = q.multiply(q.invert());
  check("q times its inverse is the identity",
        `${near(back.x, 0) && near(back.y, 0) && near(back.z, 0) && near(back.w, 1)}`,
        "true");

  // Composition is not commutative, and doing it twice is a half turn.
  const twice = q.multiply(q);
  v3("two quarter turns about z reverse x",
     new Vector3(1, 0, 0).rotateByQuaternion(twice), -1, 0, 0);

  // Slerp between a rotation and itself is that rotation.
  const same = q.slerp(q, 0.5);
  check("slerp between a rotation and itself",
        `${near(same.x, q.x) && near(same.w, q.w)}`, "true");
  // And halfway from the identity to a quarter turn is an eighth turn.
  const half = Vector4.identity().slerp(q, 0.5);
  v3("slerp halfway to a quarter turn is an eighth",
     new Vector3(1, 0, 0).rotateByQuaternion(half),
     Math.cos(Math.PI / 4), Math.sin(Math.PI / 4), 0);

  // The matrix a quaternion makes rotates the same way the quaternion does.
  v3("a quaternion's matrix agrees with it",
     new Vector3(1, 0, 0).transform(q.toMatrix()), 0, 1, 0);
  v3("Matrix.rotate agrees too",
     new Vector3(1, 0, 0).transform(Matrix.rotate(new Vector3(0, 0, 1), Math.PI / 2)),
     0, 1, 0);

  const m = Matrix.identity();
  check("the identity's trace is four", `${m.trace}`, "4");
  check("transposing twice is the original",
        `${Matrix.translate(new Vector3(1, 2, 3)).transpose().transpose().m12}`, "1");

  // The identity is the identity of multiplication, on both sides.
  const t = Matrix.translate(new Vector3(3, 5, 7));
  check("identity times a matrix", `${t.multiply(m).m12},${t.multiply(m).m14}`, "3,7");
  check("a matrix times the identity", `${m.multiply(t).m12},${m.multiply(t).m14}`, "3,7");

  // Composition: scaling then translating is not translating then scaling.
  const s = Matrix.scaling(new Vector3(2, 2, 2));
  const st = s.multiply(t);
  const ts = t.multiply(s);
  v3("scale then translate", new Vector3(1, 1, 1).transform(st), 5, 7, 9);
  v3("translate then scale", new Vector3(1, 1, 1).transform(ts), 8, 12, 16);
}

// ---------------------------------------------------------------- Rectangle

{
  const r = new Rectangle(10, 20, 100, 50);
  check("edges", `${r.left},${r.top},${r.right},${r.bottom}`, "10,20,110,70");
  v2("position", r.position, 10, 20);
  v2("size", r.size, 100, 50);
  v2("centre", r.centre, 60, 45);
  check("contains its middle", `${r.contains(new Vector2(60, 45))}`, "true");
  check("contains its origin", `${r.contains(new Vector2(10, 20))}`, "true");
  check("excludes its far edge", `${r.contains(new Vector2(110, 70))}`, "false");
  check("excludes a point outside", `${r.contains(new Vector2(5, 45))}`, "false");
  check("overlaps one it touches",
        `${r.overlaps(new Rectangle(100, 60, 50, 50))}`, "true");
  check("does not overlap one beside it",
        `${r.overlaps(new Rectangle(110, 20, 50, 50))}`, "false");
  const inset = r.inset(5);
  check("inset shrinks on every side",
        `${inset.x},${inset.y},${inset.width},${inset.height}`, "15,25,90,40");
  const moved = r.offset(new Vector2(1, 2));
  check("offset moves and keeps the size",
        `${moved.x},${moved.y},${moved.width},${moved.height}`, "11,22,100,50");
  const from = Rectangle.from(new Vector2(1, 2), new Vector2(3, 4));
  check("from a position and a size", `${from.x},${from.y},${from.width},${from.height}`,
        "1,2,3,4");
}

// -------------------------------------------------------------------- Color

{
  const c = new Color(0x11, 0x22, 0x33, 0x44);
  check("packs as 0xRRGGBBAA", c.rgba.toString(16), "11223344");
  check("unpacks", `${c.r},${c.g},${c.b},${c.a}`, "17,34,51,68");
  check("of round trips", Color.of(c.rgba).toString(), c.toString());
  check("hex without alpha is opaque", Color.hex("#112233").rgba.toString(16), "112233ff");
  check("hex with alpha", Color.hex("#11223344").rgba.toString(16), "11223344");
  check("hex without the hash", Color.hex("112233").rgba.toString(16), "112233ff");
  check("the default alpha is opaque", `${new Color(1, 2, 3).a}`, "255");

  // `toString(16)` drops a leading zero, which the expectation has to as well.
  check("withAlpha keeps the colour",
        new Color(10, 20, 30, 255).withAlpha(128).rgba.toString(16), "a141e80");
  check("fade is alpha as a fraction",
        `${new Color(10, 20, 30, 255).fade(0.5).a}`, "128");

  const mid = BLACK.lerp(WHITE, 0.5);
  check("lerp halfway between black and white", `${mid.r},${mid.g},${mid.b}`, "128,128,128");
  check("tint by white is unchanged", RED.tint(WHITE).toString(), RED.toString());
  check("tint by black is black",
        `${RED.tint(BLACK).r},${RED.tint(BLACK).g},${RED.tint(BLACK).b}`, "0,0,0");
  check("brightness up goes to white", `${new Color(100, 100, 100).brightness(1).r}`, "255");
  check("brightness down goes to black", `${new Color(100, 100, 100).brightness(-1).r}`, "0");
  check("brightness of zero changes nothing",
        `${new Color(100, 100, 100).brightness(0).r}`, "100");
  check("toString", new Color(1, 2, 3, 255).toString(), "rgba(1, 2, 3, 1)");
}

// ---------------------------------------------------------------- the scalars

{
  check("clamp below", `${clamp(-1, 0, 10)}`, "0");
  check("clamp above", `${clamp(11, 0, 10)}`, "10");
  check("clamp inside", `${clamp(5, 0, 10)}`, "5");
  check("lerp", `${lerp(0, 10, 0.25)}`, "2.5");
  check("normalize is lerp backwards", `${normalize(2.5, 0, 10)}`, "0.25");
  check("remap", `${remap(5, 0, 10, 100, 200)}`, "150");
  check("wrap inside", `${wrap(5, 0, 10)}`, "5");
  check("wrap above", `${wrap(12, 0, 10)}`, "2");
  check("wrap below", `${wrap(-1, 0, 10)}`, "9");
  check("wrap an angle", `${near(wrap(370 * DEG2RAD, 0, 2 * Math.PI), 10 * DEG2RAD)}`, "true");
  check("degrees and radians agree", `${near(180 * DEG2RAD * RAD2DEG, 180)}`, "true");
}

console.log(failures === 0 ? "\nmath: ok" : `\nmath: ${failures} failed`);
if (failures > 0) process.exit(1);
