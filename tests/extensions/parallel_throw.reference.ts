// `parallel_throw.ts` with the parallel calls written out as the loops they
// are, run under node. What each one raises is what a serial loop raises,
// which is the whole claim.
const N = 8192;

const src = new Float64Array(N);
for (let i = 0; i < N; i++) src[i] = i;

function why(e: unknown): string {
  return e instanceof Error ? e.message : String(e);
}

const names: string[] = [];
for (let k = 0; k < 4; k++) names.push("name" + k + "!");
const lens = new Float64Array(N);
for (let i = 0; i < N; i++) {
  lens[i] = names[i % 4]!.length;
}
console.log("lens " + lens[0] + " " + lens[N - 1]);

const out = new Float64Array(N);
try {
  for (let i = 0; i < N; i++) {
    if (i === 6000 || i === 4097 || i === 900) throw new Error("at " + i);
    out[i] = i * 2;
  }
  console.log("for did not throw");
} catch (e) {
  console.log("for " + why(e));
}

try {
  const doubled = new Float64Array(N);
  for (let i = 0; i < N; i++) {
    const x = src[i]!;
    if (x === 5000) throw new Error("map at " + x);
    doubled[i] = x * 2;
  }
  console.log("map did not throw");
} catch (e) {
  console.log("map " + why(e));
}

try {
  let a = 0;
  for (let i = 0; i < N; i++) {
    const b = src[i]!;
    if (b === 33) throw new Error("reduce at " + b);
    a = a + b;
  }
  console.log("reduce did not throw");
} catch (e) {
  console.log("reduce " + why(e));
}

try {
  const kept: number[] = [];
  for (let i = 0; i < N; i++) {
    const x = src[i]!;
    if (x === 77) throw new Error("filter at " + x);
    if (x % 2 === 0) kept.push(x);
  }
  console.log("filter did not throw");
} catch (e) {
  console.log("filter " + why(e));
}

// The two halves in order, which is what a `join` raising its left half's
// error comes to.
try {
  const a = ((): number => {
    if (src[1]! < 5) throw new Error("left at " + src[1]);
    return 1;
  })();
  const b = ((): number => {
    if (src[2]! < 5) throw new Error("right at " + src[2]);
    return 2;
  })();
  console.log("join " + a + " " + b);
} catch (e) {
  console.log("join " + why(e));
}

try {
  const a = ((): number => src[3]!)();
  const b = ((): number => {
    if (src[4]! < 5) throw new Error("right at " + src[4]);
    return 2;
  })();
  console.log("join " + a + " " + b);
} catch (e) {
  console.log("join " + why(e));
}

function total(from: number, to: number): number {
  if (to - from <= 64) {
    let s = 0;
    for (let i = from; i < to; i++) {
      if (src[i]! === 2222) throw new Error("leaf at " + i);
      s += src[i]!;
    }
    return s;
  }
  const mid = (from + to) >> 1;
  const a = total(from, mid);
  const b = total(mid, to);
  return a + b;
}
try {
  console.log("nested " + total(0, N));
} catch (e) {
  console.log("nested " + why(e));
}

// Every task runs and the earliest error is the one the scope raises, so the
// loop here cannot be one that stops at the first.
const slots = new Float64Array(8);
let first = "";
for (let k = 0; k < 8; k++) {
  try {
    if (k === 5 || k === 2) throw new Error("task " + k);
    slots[k] = k + 1;
  } catch (e) {
    if (first === "") first = why(e);
  }
}
console.log("scope " + (first === "" ? "did not throw" : first));
console.log("slots " + slots.join(","));

const marks = new Float64Array(4);
try {
  for (let k = 0; k < 4; k++) marks[k] = k + 1;
  throw new Error("scope body");
} catch (e) {
  console.log("body " + why(e));
}
console.log("marks " + marks.join(","));

let ran = "no";
try {
  for (let i = 0; i < N; i++) {
    if (i === 4321) throw new Error("finally at " + i);
    out[i] = i;
  }
} catch (e) {
  console.log("finally " + why(e));
} finally {
  ran = "yes";
}
console.log("ran " + ran);
