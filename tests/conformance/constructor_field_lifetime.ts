import { strictEqual } from "node:assert";

class Direct {
  value: bigint;
  constructor(seed: bigint) {
    this.value = seed + 41n;
    const old = this.value;
    this.value = seed + 43n;
    try { strictEqual(old - seed, 41n); }
    catch (error) { throw error; }
  }
}

class ThroughMethod {
  value: bigint;
  read(): bigint { return this.value; }
  constructor(seed: bigint) {
    this.value = seed + 47n;
    const old = this.read();
    this.value = seed + 53n;
    try { strictEqual(old - seed, 47n); }
    catch (error) { throw error; }
  }
}

class Derived extends ThroughMethod {
  constructor(seed: bigint) {
    super(seed);
    const old = this.read();
    this.value = seed + 59n;
    try { strictEqual(old - seed, 53n); }
    catch (error) { throw error; }
  }
}

const bits = Number(process.argv[2] ?? "521");
for (let i = 0; i < 4; i++) {
  const seed = (1n << BigInt(bits)) + BigInt(i);
  strictEqual(new Direct(seed).value - seed, 43n);
  strictEqual(new ThroughMethod(seed).value - seed, 53n);
  strictEqual(new Derived(seed).value - seed, 59n);
}
console.log("constructor field lifetimes");
