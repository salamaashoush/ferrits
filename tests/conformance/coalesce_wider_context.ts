// The right of `??` and `||` is typed by the context the whole expression is
// in, and by the left only where there is none: `g() ?? {}` returned as
// `Info | {}` is the empty object, not an `Info` missing its fields.
interface Info {
  address: string;
  port: number;
}

function found(on: boolean): Info | null {
  return on ? { address: "a", port: 1 } : null;
}

function address(on: boolean): Info | {} {
  return found(on) ?? {};
}

function label(on: boolean): Info | string {
  return found(on) || "none";
}

console.log(address(true), address(false));
console.log(label(true), label(false));
const port = (address(true) as Info).port;
console.log(port + 1);
