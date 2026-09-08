// A primitive beside layouts in an `&` is the primitive. `bigint &
// Brand<"Size">` is how Effect brands one, and the field the brand declares
// is never in the value: a branded bigint is a bigint at run time and nothing
// else, so it adds, prints and compares as one.
const TypeId = "~brand"
type TypeId = typeof TypeId
interface Brand<in out Keys extends string> {
  readonly [TypeId]: {
    readonly [K in Keys]: Keys
  }
}
type Branded<A, Key extends string> = A & Brand<Key>
type Size = Branded<bigint, "Size">
type Name = Branded<string, "Name">
type Count = Branded<number, "Count">
type Flag = Branded<boolean, "Flag">

const size = (n: bigint): Size => n as Size
const name = (s: string): Name => s as Name
const count = (n: number): Count => n as Count

const total: Size = size(12n) + size(30n) as Size
const who: Name = name("salama")
const c: Count = count(3)
const f: Flag = true as Flag
console.log(total, who.toUpperCase(), c * 2, f, total > 40n)
