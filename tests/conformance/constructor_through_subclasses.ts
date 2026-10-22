// `x.constructor` on an object whose class has subclasses is the class it was
// made by, which its vtable says: the read asks each class it can be, the
// deepest first. node's `EventEmitter` names `this.constructor.name` in its
// leak warning, for whatever subclass the program wrote.
class A {
  who(): string {
    return this.constructor.name;
  }
}
class B extends A {}
class C extends B {}
class D extends A {}

const xs: A[] = [new A(), new B(), new C(), new D()];
console.log(xs.map((x) => x.who()).join(","));
console.log(xs.map((x) => x.constructor === B).join(","));
