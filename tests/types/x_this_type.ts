class Chain {
  n = 0;
  add(k: number): this { this.n += k; return this; }
}
console.log(new Chain().add(2).add(3).n);
