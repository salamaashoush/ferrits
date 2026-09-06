export let calls = 0;
class Base {
  value: number = 7;
  read(): number { return this.value; }
}
class Bigger extends Base {
  extra: string = "larger";
  override value: number = 42;
  override read(): number { return this.value + this.extra.length; }
}
// The public result hides both the actual subclass and its extra storage.
const original: { (): typeof Base } = () => {
  calls++;
  return Bigger;
};
export const make = original;
export const makeLocal = (n: number) => {
  return class { value: number = n; };
};
export const curried: (n: number) => () => typeof Base = (n: number) => {
  return () => { calls += n; return Bigger; };
};
