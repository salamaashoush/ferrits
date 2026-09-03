// tsllvm-refuses: computed method names are not supported
//
// `[Symbol.dispose]` as a method name, which is how a class says it can be
// disposed and so is the other half of what `using` waits on. Only
// `[Symbol.iterator]` and `[Symbol.asyncIterator]` are accepted here, those
// two being how iteration is spelled rather than symbols this compiler has:
// `Symbol` is not a type, which `src/api/symbol.rs` says and `ROADMAP.md`
// lists under what is not implemented.
//
// Adding the two disposal symbols to that list is the smaller half of
// Explicit Resource Management. The larger half is the scope exit itself, in
// reverse declaration order and on the throwing path as well as the normal
// one, which `u_using_declaration.ts` is about.

class Handle {
  constructor(private readonly name: string) {}

  [Symbol.dispose](): void {
    console.log("closed", this.name);
  }
}

console.log(new Handle("one") instanceof Handle);
