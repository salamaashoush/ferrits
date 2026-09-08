// not-in-conformance: the factories are `declare const`, which no engine can run
//
// Two reads of a class whose base is an expression. `Transaction["service"]`
// in a signature is read while the file is walked, and the base is resolved
// after it: the signature is deferred and read again once every base is.
// And `extends factory("tag")<{ reason: string }>` writes the construct
// signature's own arguments on the clause, so the signature is read under
// them, and what it declares beyond the class the factory returns is the
// derived class's own field. Declarations only, inside a function nothing
// calls: the values are what Effect's runtime builds through `Object.assign`.
interface Keyed<Id, S> { readonly key: Id; readonly service: S }
declare const Service: <Self, S>() => <const Id extends string>(id: Id) => { new (_: never): Keyed<Id, S>; readonly key: Id };
interface Base { readonly tag: string }
declare const Tagged: <Tag extends string>(tag: Tag) => new <A extends Record<string, unknown>>(args: A) => Base & Readonly<A> & { readonly _tag: Tag };

function shapes(): void {
  class Transaction extends Service<Transaction, { readonly retry: boolean }>()("tx") {}
  function commit(state: Transaction["service"]): boolean { return state.retry; }
  class Boom extends Tagged("Boom")<{ readonly reason: string }> {
    why(): Boom["reason"] { return this.reason; }
  }
  console.log(typeof commit, typeof Boom);
}
console.log(typeof shapes);
