// A class method read as a value is the function JavaScript hands back:
// looked up on the object, the override the object has, and called later
// with no receiver. It was refused as a method torn off its object.

class Greeter {
  hello(name: string): string { return "hi " + name; }
  shout(): string { return this.hello("x").toUpperCase(); }
}
class Loud extends Greeter {
  override hello(name: string): string { return "HI " + name; }
}
const g: Greeter = new Loud();
const h = g.hello;
console.log(h("bob"), typeof h);
const list = ["a", "b"].map(new Greeter().hello);
console.log(list);
export {};
