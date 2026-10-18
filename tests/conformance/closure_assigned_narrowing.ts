// A binding a closure assigns, read after the call that ran the closure:
// `tsc` narrows it to what it was initialised with, and node reads what the
// closure stored. So does a `const` declared wider and initialised from it.
class Session { n: number; constructor(n: number) { this.n = n; } }
function run(make: () => void): void { make(); }
function main(): void {
  let session: Session | undefined = undefined;
  run(() => { session = new Session(7); });
  const early: Session | undefined = session;
  console.log(early === undefined ? "lost" : early.n);
  let count = 0;
  run(() => { count = 5; });
  const c: number = count;
  console.log(c);
  let flag: boolean | undefined = undefined;
  [1].forEach(() => { flag = true; });
  console.log(flag);
}
main();
