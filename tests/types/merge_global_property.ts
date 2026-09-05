// A computed property, which is the only kind a fixed layout can gain and is
// the one Swift's extensions allow. `Object.defineProperty` is the one shape
// JavaScript has for giving a prototype an accessor, so it is where a program
// writes the halves; the read is a call to the getter and the write a call to
// the setter.
declare global {
  var lastSet: string;
  interface Array<T> {
    count: number;
    tail: T[];
  }
  interface String {
    get shoutLen(): number;
  }
}

globalThis.lastSet = "";

Object.defineProperty(Array.prototype, "count", {
  get() {
    return this.length;
  },
  set(v: number) {
    globalThis.lastSet = "count=" + v;
  },
});

Object.defineProperty(Array.prototype, "tail", {
  get() {
    return this.slice(1);
  },
});

Object.defineProperty(String.prototype, "shoutLen", {
  get() {
    return this.length * 2;
  },
});

const a = [1, 2, 3];
console.log(a.count, a.tail.join(","));
a.count = 9;
console.log(lastSet, a.count);
console.log(["x", "y"].count, ["x", "y"].tail.join("/"));
console.log("abcd".shoutLen);

export {};
