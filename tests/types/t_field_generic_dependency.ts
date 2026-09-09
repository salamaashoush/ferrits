interface Box<A> { readonly value: A }
function sync<A>(thunk: () => A): Box<A> { return { value: thunk() }; }
class Gate {
  close = sync(() => this.closeUnsafe());
  closeUnsafe() { return true; }
}
console.log(new Gate().close.value);
class Chain {
  result = sync(() => { this.mark(); return this.a(); });
  mark() { return; }
  a() { return this.b(); }
  b() { return this.c(); }
  c() { return this.d(); }
  d() { return this.e(); }
  e() { return this.f(); }
  f() { return this.g(); }
  g() { return this.last; }
  get last() { return 42; }
}
class Base {
  get answer() { return this.value(); }
  value() { return "inherited"; }
}
class Child extends Base { result = sync(() => this.answer); }
console.log(new Chain().result.value, new Child().result.value);
function lazy<T>(thunk: () => T): () => T { return thunk; }
class Fields {
  early = lazy(() => this.later());
  later = lazy(() => this.answer());
  answer() { return 42; }
}
console.log(new Fields().early());
