// not-in-conformance: the factory is `declare const`, which no engine can run
//
// A class whose base is an expression carries the base signature's members
// as its statics: `Class<Self, S>` declares `Type` and `identifier` beside
// its `new`, and `(typeof ConnectionError)["Type"]` is how Effect's
// `Schema.Union` reads what a member decodes to. The signature is on record
// the moment the base resolves, ahead of the hierarchy pass that hands it
// to the class. Declarations only, inside a function nothing calls.
interface Ctor<Self, Tag extends string, R> {
  new (reason: R): { readonly reason: R }
  readonly Type: Self
  readonly identifier: Tag
}
declare const make: <Self = never, R = never>() => <const Tag extends string>(tag: Tag) => Ctor<Self, Tag, R>
interface Union<Members extends ReadonlyArray<{ readonly Type: unknown }>> {
  readonly Type: { [K in keyof Members]: Members[K]["Type"] }[number]
}

function shapes(): void {
  class Conn extends make<Conn, string>()("conn") {
    readonly kind = "conn"
    describe(): string { return `${this.kind} ${this.reason}` }
  }
  class Auth extends make<Auth, string>()("auth") {
    readonly kind = "auth"
    describe(): string { return `${this.kind} ${this.reason}` }
  }
  class Wrapped extends make<Wrapped, Union<[typeof Conn, typeof Auth]>["Type"]>()("wrapped") {
    readonly cause = this.reason
    describe(): string { return this.cause.describe() }
  }
  const ids: ["conn", "auth"] = [Conn.identifier, Auth.identifier]
  console.log(typeof Wrapped, ids)
}
console.log(typeof shapes)
