// A class declared inside a function settles an unannotated field from its
// initialiser the way a top-level class does: the pass that types those ran
// before the class existed, so it runs once more for the class, and what is
// still the recovery type is reported there rather than never. `readonly
// cause = this.reason` over an inherited field is Effect's `SqlError`.
class Base {
  readonly reason: string
  constructor(reason: string) { this.reason = reason }
}
function shapes(tag: string): string {
  class Wrapped extends Base {
    readonly cause = this.reason
    readonly label = `${tag}:${this.reason.length}`
    describe(): string { return `${this.label} ${this.cause.toUpperCase()}` }
  }
  return new Wrapped("boom").describe()
}
console.log(shapes("x"), shapes("yy"))
