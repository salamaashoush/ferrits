// Every compound operator and `++`/`--` through a setter, which reads through
// the getter once and hands the setter the result; and every compound
// operator into a typed array, in range and past the end.

class Counter {
  #n = 1;
  static #total = 10;
  get n(): number {
    console.log("get", this.#n);
    return this.#n;
  }
  set n(v: number) {
    console.log("set", v);
    this.#n = v;
  }
  static get total(): number {
    return Counter.#total;
  }
  static set total(v: number) {
    Counter.#total = v;
  }
}

class Doubled extends Counter {
  override set n(v: number) {
    super.n = v * 2;
  }
  override get n(): number {
    return super.n;
  }
}

const c = new Counter();
c.n += 2;
c.n *= 3;
c.n -= 1;
c.n **= 2;
c.n %= 7;
c.n <<= 2;
console.log("post", c.n++, "pre", ++c.n, "dec", c.n--);
console.log(c.n ||= 5, c.n &&= 0, c.n ||= 4, c.n ??= 9);
Counter.total += 5;
Counter.total++;
console.log("total", Counter.total, --Counter.total);

let asked = 0;
function counter(): Counter {
  asked++;
  return c;
}
counter().n += 1;
counter().n++;
console.log("asked", asked);

const d: Counter = new Doubled();
d.n += 1;
d.n++;
console.log("doubled", d.n);

const t = new Int32Array([1, 2, 3, 4, 5, 6, 7]);
t[0]! |= 8;
t[1]! <<= 3;
t[2]! ^= 1;
t[3]! **= 2;
t[4]! &= 12;
t[5]! >>= 1;
t[6]! >>>= 0;
t[6]! -= 20;
t[6]! >>>= 1;
console.log(t);

const u = new Uint8Array([200, 0, 5]);
u[0]! += 100;
console.log(u[1] ||= 3, u[2] &&= 7, u[0] ??= 1, u[9] ??= 4, u[9] ||= 6, u[9] &&= 8, u);

const f = new Float32Array([1.5, 2.5]);
f[0]! **= 3;
f[1]! |= 1;
f[5]! += 1;
console.log(f);

const plain = [1, 0];
console.log(plain[0] &&= 5, plain[1] &&= 5, plain[9] &&= 5, plain);
