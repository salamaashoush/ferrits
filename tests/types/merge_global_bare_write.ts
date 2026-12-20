// ferrits-refuses: is declared and nothing gives it a value
//
// The bare write does not register one, and that is the engines' rule rather
// than this compiler's: `declare global` only appears in a module, TS2669
// being what `tsc` answers anywhere else, and a bare write to an undeclared
// name in a module throws `ReferenceError: appName is not defined` under node
// and bun both. `globalThis.appName = ...` is what gives it a value.
declare global {
  var appName: string;
}

appName = "demo";

console.log(appName);

export {};
