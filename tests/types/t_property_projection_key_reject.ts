// tsc-rejects: TS2344
type Wrong = Pick<{ value: number }, "missing">;
const wrong: Wrong = { missing: 1 };
console.log(wrong);
export {};
