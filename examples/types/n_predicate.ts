function isStr(v: string | number): v is string { return typeof v === "string"; }
function f(v: string | number): number { return isStr(v) ? v.length : v; }
console.log(f("abc"), f(3));
