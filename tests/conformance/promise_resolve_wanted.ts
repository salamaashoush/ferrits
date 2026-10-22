// `Promise.resolve(x)` with no type argument written takes its `T` from what
// the call is wanted as, so a literal returned as an `IteratorResult` keeps
// its `done: true`.
function done(): Promise<IteratorResult<number[]>> {
  return Promise.resolve({ value: undefined, done: true });
}
function step(): Promise<IteratorResult<number[]>> {
  return Promise.resolve({ value: [1], done: false });
}
done().then((r) => console.log(r.done, r.value));
step().then((r) => console.log(r.done, r.value));
