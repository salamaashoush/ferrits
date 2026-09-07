// tsc-rejects: TS2322
type State = { done?: true; value: number } | { done: false; value: string };
function value(state: State): string {
  if (!state.done) return state.value;
  return "done";
}
console.log(value({ value: 1 }));
