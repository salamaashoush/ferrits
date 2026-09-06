// tsc-rejects: TS2344
type Wrong = ReturnType<new() => { value: number }>;
const value: Wrong = { value: 1 };
console.log(value);
