// Eight classes deep, with the leaf reached through a base-typed array. Each
// level adds a field, so the leaf's layout begins with all seven above it, and
// each level overrides the method so the call has eight implementations and
// falls off the end of what speculation will unroll.
class L0 { v0: number; constructor(v: number) { this.v0 = v } sum(): number { return this.v0 } }
class L1 extends L0 { v1: number; constructor(v: number) { super(v); this.v1 = v } sum(): number { return super.sum() + this.v1 } }
class L2 extends L1 { v2: number; constructor(v: number) { super(v); this.v2 = v } sum(): number { return super.sum() + this.v2 } }
class L3 extends L2 { v3: number; constructor(v: number) { super(v); this.v3 = v } sum(): number { return super.sum() + this.v3 } }
class L4 extends L3 { v4: number; constructor(v: number) { super(v); this.v4 = v } sum(): number { return super.sum() + this.v4 } }
class L5 extends L4 { v5: number; constructor(v: number) { super(v); this.v5 = v } sum(): number { return super.sum() + this.v5 } }
class L6 extends L5 { v6: number; constructor(v: number) { super(v); this.v6 = v } sum(): number { return super.sum() + this.v6 } }
class L7 extends L6 { v7: number; constructor(v: number) { super(v); this.v7 = v } sum(): number { return super.sum() + this.v7 } }

const N = 20000000;
const xs: L0[] = [];
for (let i = 0; i < 64; i++) xs.push(new L7(i));

const start = Date.now();
let s = 0;
for (let i = 0; i < N; i++) s += xs[i & 63]!.sum();
console.log("deep_chain:" + (Date.now() - start));
console.log("check:" + s);
