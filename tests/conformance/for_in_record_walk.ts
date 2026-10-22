// `for...in` over a record visits the keys it had when the loop began, in
// the order the object lists them, each only if it is still there at its
// turn: a key deleted before its turn is skipped unless it was set again, and
// a key added during the loop is not visited.
function walk(label: string, r: Record<string, number>, body: (k: string, r: Record<string, number>) => void) {
  const seen: string[] = []
  for (const k in r) {
    seen.push(k)
    body(k, r)
  }
  console.log(label, seen.join(","), JSON.stringify(r))
}
const make = (): Record<string, number> => ({ salama: 1, ashoush: 2, c: 3, d: 4 })
walk("plain", make(), () => {})
walk("delete ahead", make(), (k, r) => { if (k === "salama") delete r["c"] })
walk("delete and set again", make(), (k, r) => { if (k === "salama") { delete r["c"]; r["c"] = 30 } })
walk("delete self, set self", make(), (k, r) => { delete r[k]; r[k] = 9 })
walk("add", make(), (k, r) => { r[`${k}!`] = 0 })
walk("delete all", make(), (k, r) => { for (const j in r) delete r[j] })
const numbers: Record<string, number> = { b: 1, 10: 2, a: 3, 2: 4 }
walk("integer keys", numbers, (k, r) => { if (k === "2") delete r["a"] })

function first(r: Record<string, number>): string {
  for (const k in r) {
    if (r[k]! > 1) return k
  }
  return "none"
}
function thrower(r: Record<string, number>): string {
  try {
    for (const k in r) {
      if (k === "c") throw new Error(`at ${k}`)
    }
  } catch (e) {
    return (e as Error).message
  }
  return "no throw"
}
const r = make()
let picked = ""
for (const k in r) {
  if (k === "salama") continue
  if (k === "d") break
  picked += k
}
console.log(first(r), thrower(r), picked)
delete r["salama"]
r["salama"] = 5
console.log(Object.keys(r).join(","), first(r))
let outer = 0
for (const a in r) for (const b in r) if (a < b) outer++
console.log(outer)
type Headerish = Record<"Content-Type", string> | Record<string, string | string[]>
const unioned = (n: number): Headerish => n > 0 ? { "Content-Type": "application/json" } : { salama: "1", ashoush: ["2", "3"] }
for (const n of [1, 0]) {
  const h = unioned(n)
  const names: string[] = []
  for (const k in h) names.push(k)
  console.log(names.join(","))
}
type Mixed = { salama: number; ashoush?: number } | Record<string, number>
const mixed = (n: number): Mixed => n > 0 ? { salama: n } : { a: 1, b: 2 }
for (const n of [1, 0]) {
  const m = mixed(n)
  const names: string[] = []
  for (const k in m) {
    names.push(k)
    if (n === 0 && k === "a") delete (m as Record<string, number>)["b"]
  }
  console.log(names.join(","))
}
