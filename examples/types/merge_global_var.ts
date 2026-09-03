// tsllvm-refuses: a program cannot add `appName` to `globalThis`
//
// A global the program declares and then writes, which is what a shim package
// does and what the `declare global` half of item 2 has to cover. node prints
// it twice, once through `globalThis` and once bare. The refusal is right for
// a program that declared nothing and wrong for this one.
declare global {
  var appName: string;
}

globalThis.appName = "demo";

console.log(globalThis.appName, appName);

export {};
