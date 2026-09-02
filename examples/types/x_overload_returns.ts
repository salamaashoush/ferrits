// tsllvm-refuses: one body cannot return both
// Overloads whose return types differ. TypeScript never checks the
// implementation against them, so `k(1)` answering a `number` is a promise
// nothing verifies. One body here returns one type, and narrowing the result
// where the call is would be a test on a value the callee never tagged.
function k(a: number): number;
function k(a: string): string;
function k(a: number | string): number | string { return a; }
console.log(k(1), k("s"));
