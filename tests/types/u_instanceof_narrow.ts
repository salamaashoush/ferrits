class A { a = 1 }
class B { b = "x" }
function show(v: A | B): string { return v instanceof A ? `${v.a}` : v.b; }
console.log(show(new A()), show(new B()));
