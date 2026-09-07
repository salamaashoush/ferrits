// tsc-rejects: TS2345
function value(state: IteratorResult<number, string>): void { console.log(state.done); }
value({ done: true, value: 1 });
