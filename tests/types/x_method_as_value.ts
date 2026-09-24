// tsllvm-refuses: a method read as a value loses its receiver
// `c.m` on its own, where `m` reads `this`. JavaScript answers the method
// with no receiver bound, so calling it reads `this` as `undefined` and a
// body that touches a field walks a null pointer. Refusing the read is where
// that can still be said; the alternative is a test for an absent receiver on
// every method call, paid by every call that was fine. A method that never
// reads `this` is read as the function it is. `bind`, `call` and `apply` all
// name the receiver and all work.
class C { n = 3; m(): number { return this.n; } }
const c = new C();
const f = c.m;
console.log(f.call(c));
