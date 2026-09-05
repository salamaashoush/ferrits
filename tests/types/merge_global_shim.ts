// The file that carries an extension is rarely the file that calls it: a shim
// declares the member and writes it, and every file in the graph has it from
// then on. That is what `declare global` means to `tsc` and what a module that
// has run its patch means to node, so the two agree and this agrees with both.
declare global {
  interface Array<T> {
    second(): T | undefined;
  }
  interface Map<K, V> {
    getOr(k: K, or: V): V;
  }
}

Array.prototype.second = function () {
  return this[1];
};

Map.prototype.getOr = function (k, or) {
  const v = this.get(k);
  return v === undefined ? or : v;
};

export const loaded = true;
