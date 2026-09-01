// `super.m()` up a chain of four. Each link is exact at the call site: the
// class `super` names is written down, so none of these needs a vtable.
class A1 { v(): number { return 1; } }
class B1 extends A1 { v(): number { return super.v() + 1; } }
class C1 extends B1 { v(): number { return super.v() + 1; } }
class D1 extends C1 { v(): number { return super.v() + 1; } }

const N = 50000000;
const ds: D1[] = [];
for (let i = 0; i < 64; i++) ds.push(new D1());
const start = Date.now();
let s = 0;
for (let i = 0; i < N; i++) s += ds[i & 63]!.v();
console.log("superchain:" + (Date.now() - start));
console.log("check:" + s);
