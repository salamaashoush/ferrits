// tsc-rejects: TS2322
type NumberNames = { [P in 1 | 2]: P };
const wrong: NumberNames = { 1: 2, 2: 1 };
console.log(wrong);
