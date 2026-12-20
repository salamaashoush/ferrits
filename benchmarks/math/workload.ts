import { integerSqrt } from "@ferrits/math";
import { gcd } from "@ferrits/math/integer";
import { Matrix, Vector3 } from "@ferrits/math/linear";
import { transformPoints3 } from "@ferrits/math/batch";

class Rng {
  state: number;

  constructor(state: number) { this.state = state; }

  next(): number {
    let x = this.state;
    x ^= x << 13;
    x ^= x >>> 17;
    x ^= x << 5;
    this.state = x >>> 0;
    return this.state;
  }

  integer(): bigint {
    return (BigInt(this.next()) << 96n) | (BigInt(this.next()) << 64n)
      | (BigInt(this.next()) << 32n) | BigInt(this.next());
  }

  component(): number { return ((this.next() & 65535) - 32768) / 4096; }
  vector(): Vector3 { return new Vector3(this.component(), this.component(), this.component()); }
  matrix(): Matrix {
    return new Matrix(
      this.component(), this.component(), this.component(), this.component(),
      this.component(), this.component(), this.component(), this.component(),
      this.component(), this.component(), this.component(), this.component(),
      this.component(), this.component(), this.component(), this.component(),
    );
  }
}

class Corpus {
  integers: bigint[] = [];
  divisors: bigint[] = [];
  vectors: Vector3[] = [];
  others: Vector3[] = [];
  matrices: Matrix[] = [];
  factors: Matrix[] = [];
  points = new Float64Array(192);
  output = new Float64Array(192);

  constructor(seed: number) {
    const rng = new Rng(seed);
    for (let i = 0; i < 1024; i++) {
      this.integers.push(rng.integer());
      this.divisors.push(rng.integer());
      this.vectors.push(rng.vector());
      this.others.push(rng.vector());
      this.matrices.push(rng.matrix());
      this.factors.push(rng.matrix());
    }
    this.integers[0] = 0n;
    this.integers[1] = 1n;
    this.integers[2] = (1n << 64n) - 1n;
    this.integers[3] = (1n << 128n) - 1n;
    this.integers[4] = 1n << 126n;
    this.divisors[0] = 0n;
    for (let i = 0; i < this.points.length; i++) this.points[i] = rng.component();
  }
}

function roots(data: Corpus, count: number): bigint {
  let sum = 0n;
  for (let i = 0; i < count; i++) {
    sum = BigInt.asUintN(64, sum + integerSqrt(data.integers[i & 1023]!));
  }
  return sum;
}

function divisors(data: Corpus, count: number): bigint {
  let sum = 0n;
  for (let i = 0; i < count; i++) {
    sum = BigInt.asUintN(64, sum + gcd(data.integers[i & 1023]!, data.divisors[i & 1023]!));
  }
  return sum;
}

function vectors(data: Corpus, count: number): number {
  let sum = 0;
  for (let i = 0; i < count; i++) {
    const a = data.vectors[i & 1023]!, b = data.others[i & 1023]!;
    sum += a.scale(0.375).add(b).dot(a.add(b.scale(-0.25)));
  }
  return sum;
}

function matrixSum(m: Matrix): number {
  let sum = 0;
  sum += m.m0; sum += m.m4; sum += m.m8; sum += m.m12;
  sum += m.m1; sum += m.m5; sum += m.m9; sum += m.m13;
  sum += m.m2; sum += m.m6; sum += m.m10; sum += m.m14;
  sum += m.m3; sum += m.m7; sum += m.m11; sum += m.m15;
  return sum;
}

function matrices(data: Corpus, count: number): number {
  let sum = 0;
  for (let i = 0; i < count; i++) {
    sum += matrixSum(data.matrices[i & 1023]!.multiply(data.factors[i & 1023]!));
  }
  return sum;
}

function points(data: Corpus, count: number): number {
  let sum = 0;
  for (let i = 0; i < count; i++) {
    transformPoints3(data.output, data.points, data.matrices[i & 1023]!);
    for (let j = 0; j < data.output.length; j++) sum += data.output[j]!;
  }
  return sum;
}

const mode = process.argv[2] ?? "integer_sqrt";
const count = Number(process.argv[3] ?? "100000");
const seed = Number(process.argv[4] ?? "2654435769");
const phase = process.argv[5] ?? "check";
if (!Number.isSafeInteger(count) || count < 1 || !Number.isInteger(seed)
    || seed < 0 || seed > 4294967295 || (phase !== "check" && phase !== "time")) {
  throw new RangeError("expected positive safe iteration count, u32 seed, and check or time");
}
if (mode !== "integer_sqrt" && mode !== "gcd" && mode !== "vector3"
    && mode !== "matrix" && mode !== "transform_points3") throw new Error("unknown math workload");
const data = new Corpus(seed);
let integer = 0n;
let floating = 0;
const start = phase === "time" ? process.hrtime.bigint() : 0n;
if (mode === "integer_sqrt") integer = roots(data, count);
else if (mode === "gcd") integer = divisors(data, count);
else if (mode === "vector3") floating = vectors(data, count);
else if (mode === "matrix") floating = matrices(data, count);
else floating = points(data, count);
const elapsed = phase === "time" ? process.hrtime.bigint() - start : 0n;
if (mode !== "integer_sqrt" && mode !== "gcd") {
  const bits = new DataView(new ArrayBuffer(8));
  bits.setFloat64(0, floating, true);
  integer = bits.getBigUint64(0, true);
}
console.log(`library ${mode} ${count} ${seed} ${integer} ${elapsed} ns`);
