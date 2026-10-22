// An object's own `toString` and `valueOf` are what converting it calls: a
// template and `String()` ask for the string, and `+` asks for the primitive
// with no hint, which is `valueOf` first. An object literal's members are as
// much its own as a class's methods.
const salama = { name: "salama", toString() { return "user " + this.name; } };
console.log(String(salama), `${salama}`, "x" + salama);

const doubled = { v: 3, toString() { return this.v * 2; } };
console.log(String(doubled), `${doubled}`);

const arrow = { toString: () => "arrow" };
console.log(`${arrow}`, String(arrow));

const plain = { a: 1 };
console.log(String(plain), `${plain}`, "p" + plain);

const valued = { valueOf() { return 5; } };
console.log("x" + valued, `${valued}`, String(valued));

const both = { valueOf() { return 7; }, toString() { return "seven"; } };
console.log("x" + both, `${both}`, String(both));

class Money {
  cents: number;
  constructor(cents: number) { this.cents = cents; }
  valueOf(): number { return this.cents / 100; }
  toString(): string { return "$" + this.cents; }
}
const m = new Money(250);
console.log("pay " + m, `${m}`, String(m));

class Ashoush { toString(): string { return "<ashoush>"; } }
let acc = "total ";
acc += m;
acc += new Ashoush();
acc += [1, 2];
console.log(acc);

const box = { s: "x" };
box.s += m;
box.s += new Ashoush();
console.log(box.s);
