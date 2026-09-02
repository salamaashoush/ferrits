class C {
  n = 1;
  get(this: C): number { return this.n; }
}
console.log(new C().get());
