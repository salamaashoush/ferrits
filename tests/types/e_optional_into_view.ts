// tsc-rejects: TS2322
// A value that may be absent is not a value of an interface of methods:
// the witness would be made from the null pointer and called through it.
interface View { version(v: string): string }
async function peek(name: string): Promise<View | undefined> {
  return name === "" ? undefined : { version: (v) => `${name}@${v}` };
}
const pending: Promise<View> = peek("x");
pending.then((v) => console.log(v.version("1")));
