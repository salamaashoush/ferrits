// An arrow field a base declares is called through as a receiver field from
// every class under it, and a name another class of the hierarchy declares
// again stays a field each constructor stores into.
class Base {
  n = 1
  get = (k: string): string => `${k}${this.n}`
  over = (): string => "base"
}
class Mid extends Base {
  m = 2
  over = (): string => `mid${this.m}`
}
class Leaf extends Mid {}
const xs: Base[] = [new Base(), new Mid(), new Leaf()]
for (const x of xs) console.log(x.get("k"), x.over(), x instanceof Mid)
const l = new Leaf()
const g = l.get
console.log(g("z"), g === l.get, l)
