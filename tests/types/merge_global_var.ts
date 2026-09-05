// A global the program declares and writes, which is a slot rather than a
// member: one module global, read by name and through `globalThis` alike, so
// `typeof` and `in` answer off the layout the way every other global's do.
declare global {
  var appName: string;
  var hits: number;
}

globalThis.appName = "demo";
globalThis.hits = 0;
hits = hits + 1;

console.log(globalThis.appName, appName);
console.log(globalThis.hits, hits);
console.log(typeof appName, "appName" in globalThis);

export {};
