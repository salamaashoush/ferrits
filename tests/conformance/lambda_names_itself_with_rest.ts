// A lambda with a rest names itself in its own body, as a once wrapper taking
// itself off a list does, inside a generic class and out.
type Fn = (...args: any[]) => void;
const kept: Fn[] = [];
class C<T extends unknown[]> {
  run(): (...args: T) => void {
    const w = (...args: T): void => { console.log("w", args.length, kept.includes(w as Fn)); };
    kept.push(w as Fn);
    return w;
  }
}
new C<[number]>().run()(5);
const z = (...args: [number]): void => { console.log("z", kept.includes(z as Fn)); };
kept.push(z as Fn);
z(1);
