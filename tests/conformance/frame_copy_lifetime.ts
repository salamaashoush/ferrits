import { strictEqual } from "node:assert";

class Counter {
  value: number;
  text: string;
  payload: bigint;
  constructor(payload: bigint) {
    this.value = 0;
    this.text = "salama";
    this.payload = payload;
  }
  next(): number { this.value++; return this.value; }
  wrapped(): number { return this.next(); }
}

function walk(limit: number, failAt: number, payload: bigint): number {
  const counter = new Counter(payload);
  let sum = 0;
  try {
    for (let i = 0; i < limit; i++) {
      const alias = counter;
      sum += alias.wrapped();
      if (i === failAt) throw new Error("salama counter");
      counter.text += ":";
    }
  } catch {
    strictEqual(counter.text.length, 6 + counter.value - 1);
    strictEqual(counter.payload, payload);
  }
  strictEqual(counter.payload, payload);
  return sum;
}

for (const payload of [0n, 1n << 200n, -(1n << 211n)]) {
  strictEqual(walk(0, -1, payload), 0);
  strictEqual(walk(1, -1, payload), 1);
  strictEqual(walk(1.5, -1, payload), 3);
  strictEqual(walk(100, -1, payload), 5050);
  strictEqual(walk(100, 3, payload), 10);
  strictEqual(walk(NaN, -1, payload), 0);
}

class Holder {
  values: bigint[];
  constructor(seed: bigint) { this.values = [seed + 1n, seed - 1n]; }
  read(): bigint { return this.values[0]! + this.values[1]!; }
}

function owned(limit: number, enabled: number, failAt: number): void {
  const seed = 1n << 173n;
  const holder = new Holder(seed);
  try {
    for (let i = 0; i < limit && enabled > 0; i++) {
      const alias = holder;
      strictEqual(alias.read(), seed * 2n);
      if (i === failAt) throw new Error("salama payload");
    }
  } catch {
    strictEqual(holder.read(), seed * 2n);
  }
  strictEqual(holder.read(), seed * 2n);
}

for (const count of [0, 1, 17]) {
  for (const enabled of [-1, 1]) {
    for (const failAt of [-1, 0, 8, 16]) owned(count, enabled, failAt);
  }
}
for (let i = 0; i < 17; i++) {
  const seed = (1n << 181n) + BigInt(i);
  let source = new Holder(seed);
  const old = source;
  source = new Holder(-seed);
  strictEqual(old.read(), seed * 2n);
  strictEqual(source.read(), -seed * 2n);
}
console.log("frame copy lifetime");
