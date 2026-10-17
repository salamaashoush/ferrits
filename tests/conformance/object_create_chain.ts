// A prototype made out of another, `Object.assign(Object.create(P), {...})`,
// which is how Effect's `internal/option.ts` builds `SomeProto` and
// `NoneProto` over one `CommonProto`: each holds its own properties as slots
// and reads the rest through the one it was made from. Objects made out of
// one prototype with different properties are different layouts, as an
// engine's hidden classes are.
interface Option { readonly _tag: "Some" | "None"; show(): string; isSome(): boolean; label(): string }
interface Some extends Option { readonly _tag: "Some"; readonly value: number }
const CommonProto = {
  show(this: Option): string { return this.isSome() ? `Some(${this.label()})` : "None" },
}
const SomeProto = Object.assign(Object.create(CommonProto), {
  _tag: "Some",
  isSome() { return true },
  label(this: Some) { return String(this.value) },
})
const NoneProto = Object.assign(Object.create(CommonProto), {
  _tag: "None",
  isSome() { return false },
  label() { return "" },
})
const none: Option = Object.create(NoneProto)
const some = (value: number): Option => {
  const a = Object.create(SomeProto)
  a.value = value
  return a
}
const pair = (l: number, r: number) => Object.assign(Object.create(CommonProto), { l, r })
const xs = [some(1), none, some(3)]
for (const x of xs) console.log(x.show(), x._tag, x.isSome(), Object.keys(x))
console.log(xs, JSON.stringify(xs))
const p = pair(1, 2)
console.log(p.l + p.r, p, Object.keys(p))
