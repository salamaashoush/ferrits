// `"k" in x` over a class that lacks `k` asks which class the object is:
// true for one below it that declares `k`, false for the rest, and where one
// class declares it the branch reads `x` as that class.
class A { a = 1; }
class B extends A { b = 2; }
class C extends A { c = 3; }
class D extends B { d = 4; }
function f(x: A): void {
  if ("b" in x) console.log("B", x.b); else console.log("not B");
  console.log("c" in x, "a" in x, "zz" in x);
}
f(new A()); f(new B()); f(new C()); f(new D());
