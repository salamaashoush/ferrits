// An `any[]` is an `unknown[]`, each element being the same boxed cell under
// looser checking, so it goes into a parameter declared either way.
class Sink {
  seen: number[] = [];
  take(xs: unknown[]): void {
    this.seen.push(xs.length);
  }
  direct(...args: any[]): void {
    this.take(args);
  }
  later(...args: any[]): void {
    queueMicrotask(() => this.take(args));
  }
}
const s = new Sink();
s.direct(1, "two");
s.later(1, 2, 3);
const held: any[] = [true];
s.take(held);
queueMicrotask(() => console.log(s.seen));
