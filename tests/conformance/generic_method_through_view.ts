// A class that implements an interface with a method of type parameters of its
// own satisfies the interface's generic member, the way Effect's
// `FiberImpl.getRef<X>` is a `Fiber`'s `getRef`: the view calls an instance
// made at the bounds and the call reads its own result, while a call on the
// class instantiates for its type arguments.
interface Ref<A> { readonly key: string; readonly def: A }
interface Reader { getRef: <A>(ref: Ref<A>) => A; readonly id: number }
class Impl implements Reader {
  readonly id = 7
  readonly store = new Map<string, unknown>([["n", 42]])
  getRef<X>(ref: Ref<X>): X { return (this.store.has(ref.key) ? this.store.get(ref.key) : ref.def) as X }
}
const r: Reader = new Impl()
const N: Ref<number> = { key: "n", def: 0 }
const S: Ref<string> = { key: "s", def: "none" }
const i = new Impl()
console.log(r.id, i.getRef(N) + 1, i.getRef(S).toUpperCase(), String(r.getRef(N)), String(r.getRef(S)))
