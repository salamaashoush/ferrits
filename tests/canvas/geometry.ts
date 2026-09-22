// The Geometry Interfaces through their globals, with nothing imported, which
// is how a program written for a page reaches them. No device and no window:
// these are numbers, and every expected value below is worked out by hand
// from the standard's definitions.

function check(value: boolean, message: string): void {
  if (!value) throw new Error(message);
}

function near(a: number, b: number): boolean {
  return Math.abs(a - b) < 1e-9;
}

function name(f: () => unknown): string {
  try {
    f();
  } catch (e) {
    return (e as Error).name + " " + (e as Error).message;
  }
  return "nothing";
}

// A new matrix is the 2D identity.
const identity = new DOMMatrix();
check(identity.isIdentity && identity.is2D, "a new matrix is the 2D identity");
check(identity.toString() === "matrix(1, 0, 0, 1, 0, 0)", "and prints so: " + identity.toString());

// Composition applies the right-hand matrix to a point first.
const moved = new DOMMatrix().translate(10, 20).scale(2);
const p = moved.transformPoint({ x: 1, y: 1 });
check(p.x === 12 && p.y === 22, "scaled then translated: " + p.x + "," + p.y);
check(moved.a === 2 && moved.e === 10 && moved.f === 20, "the six 2D names");

// A quarter turn takes x to y.
const turned = new DOMMatrix().rotate(90).transformPoint({ x: 1, y: 0 });
check(near(turned.x, 0) && near(turned.y, 1), "rotate(90) takes x to y");
const axis = new DOMMatrix().rotateAxisAngle(0, 0, 1, 90);
check(near(axis.a, 0) && near(axis.b, 1) && axis.is2D, "about z is a 2D turn");
const tilted = new DOMMatrix().rotate(10, 0, 0);
check(!tilted.is2D, "about x is not 2D");

// A transform list, as a page's CSS writes one.
const listed = new DOMMatrix("translate(10px, 5px) rotate(90deg)");
const q = listed.transformPoint({ x: 1, y: 0 });
check(near(q.x, 10) && near(q.y, 6), "a transform list: " + q.x + "," + q.y);
check(name(() => new DOMMatrix("translate(1em)")).startsWith("Error SyntaxError"),
  "a relative length is refused");

// The inverse, and a singular one.
const back = new DOMMatrix().translate(10, 20).inverse();
check(back.e === -10 && back.f === -20 && back.is2D, "the inverse of a translation");
const flat = new DOMMatrix([1, 0, 0, 0, 0, 0]).inverse();
check(Number.isNaN(flat.a) && !flat.is2D, "a singular matrix inverts to NaN and 3D");
const deep = new DOMMatrix().translate(1, 2, 3).rotate(30, 40, 50);
const round = deep.multiply(deep.inverse());
check(near(round.m11, 1) && near(round.m42, 0) && near(round.m33, 1), "a 3D matrix times its inverse");

// Writing the third dimension makes a matrix 3D, and it prints so.
const raised = new DOMMatrix();
raised.m33 = 2;
check(!raised.is2D && raised.toString().startsWith("matrix3d(1, 0, 0, 0,"), "m33 makes it 3D");

// The checks the standard makes of what it is given.
check(name(() => new DOMMatrix([1, 2, 3])).startsWith("TypeError"), "three numbers is not a matrix");
check(name(() => DOMMatrix.fromMatrix({ a: 2, m11: 3 })).startsWith("TypeError"),
  "a and m11 disagreeing");
check(name(() => DOMMatrix.fromMatrix({ m33: 2, is2D: true })).startsWith("TypeError"),
  "a 2D matrix with a third dimension");

// Round trips.
const again = DOMMatrix.fromFloat64Array(deep.toFloat64Array());
check(again.m43 === deep.m43 && again.m12 === deep.m12, "through a Float64Array");
const skewed = new DOMMatrix().skewX(45);
check(near(skewed.c, 1), "skewX(45) shears by one");
const pre = new DOMMatrix().translate(5, 0).preMultiplySelf({ a: 2, d: 2 });
check(pre.e === 10, "pre-multiplied, the scale applies after the translation");
const json = moved.toJSON();
check(json.m41 === 10 && json.is2D && !json.isIdentity, "toJSON");

// Rectangles measured either way, quads and points.
const rect = new DOMRect(10, 20, -5, -5);
check(rect.left === 5 && rect.right === 10 && rect.top === 15 && rect.bottom === 20,
  "a negative size measures the other way");
rect.width = 30;
check(rect.right === 40, "and a written width moves the right edge");
const bounds = DOMQuad.fromRect({ x: 1, y: 2, width: 3, height: 4 }).getBounds();
check(bounds.x === 1 && bounds.y === 2 && bounds.width === 3 && bounds.height === 4,
  "a quad's bounds");
const point = new DOMPoint(1, 2).matrixTransform({ e: 5 });
check(point.x === 6 && point.y === 2 && point.w === 1, "a point through a matrix");
const list = new DOMRectList([new DOMRect(1, 1, 1, 1)]);
check(list.length === 1 && list.item(0) !== null && list.item(1) === null, "a list of rectangles");
check(DOMPointReadOnly.fromPoint({ x: 7 }).x === 7 && DOMRectReadOnly.fromRect({ y: 3 }).y === 3,
  "the read-only halves");

console.log("canvas geometry: ok");
