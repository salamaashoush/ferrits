import { dual, flow, pipe } from "effect/Function";

const add = dual(2, (self: number, amount: number): number => self + amount);
console.log(pipe(20, add(1), flow((n: number) => n * 2, (n: number) => n + 1)));

const addThree = dual(3, (self: number, a: number, b: number): number => self + a + b);
const addFour = dual(4, (self: number, a: number, b: number, c: number): number => self + a + b + c);
const selected = dual((args: IArguments) => args.length === 2, (self: number, amount: number): number => self + amount);
console.log(add(20, 1), addThree(1, 2, 3), pipe(1, addThree(2, 3)));
console.log(addFour(1, 2, 3, 4), pipe(1, addFour(2, 3, 4)));
console.log(selected(20, 1), pipe(20, selected(1)));
