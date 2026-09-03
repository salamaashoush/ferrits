// tsllvm-refuses: `using` is declared and not built
//
// Explicit Resource Management, which is ES2027. `tsc` accepts this and both
// engines run it; what this compiler does not have is the disposal.
//
// The initialiser is `null` on purpose, which the specification allows and
// which disposes nothing: it is the one shape of this declaration that reaches
// the refusal without also needing `[Symbol.dispose]`, which is refused on its
// own in `u_symbol_dispose_method.ts`. So this probe asks about `using` and
// nothing else.
//
// It is here because of how this used to fail rather than because it is
// missing. `using` parsed as an ordinary binding and compiled as one, so the
// declaration succeeded, the body ran, and the disposal never happened: a
// program that closed a handle at scope exit leaked it and was told nothing.
// A refusal naming it is the contract; a binding that quietly forgets half of
// what it means is the failure mode the contract exists to stop.

function work(): void {
  using nothing = null;
  console.log("body", nothing);
}

work();
