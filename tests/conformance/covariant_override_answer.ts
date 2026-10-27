// An override that answers a narrower type than the slot it fills, a getter
// and two methods, called through the base: the slot's word is the base's,
// and the override's answer is converted into it.

class A {
  get flag(): boolean | undefined { return undefined; }
  value(): number | undefined { return undefined; }
  name(): string | null { return null; }
}
class B extends A {
  override get flag(): boolean { return true; }
  override value(): number { return 42; }
  override name(): string { return "b"; }
}
function show(a: A): void { console.log(a.flag, a.value(), a.name()); }
show(new A());
show(new B());
