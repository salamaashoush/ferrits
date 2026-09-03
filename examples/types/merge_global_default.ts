// The declaration says the caller may leave the argument out and the body
// supplies what it gets instead, which is the same split an overload signature
// and its implementation already have. Inside the body it is a `string`, not a
// `string | undefined`; what the caller may pass is unchanged.
declare global {
  interface Array<T> {
    tag(prefix?: string): string;
    padTo(n: number, fill: T): T[];
    joinAll(...extra: string[]): string;
  }
}

Array.prototype.tag = function (prefix = "#") {
  return prefix + this.length;
};

Array.prototype.padTo = function (n, fill) {
  const out = this.slice();
  while (out.length < n) out.push(fill);
  return out;
};

Array.prototype.joinAll = function (...extra: string[]) {
  return this.join(",") + "|" + extra.join(",");
};

console.log([1, 2, 3].tag(), [1].tag("n"));
console.log([1, 2].padTo(4, 0).join(""));
console.log([1, 2].joinAll("a", "b"));

export {};
