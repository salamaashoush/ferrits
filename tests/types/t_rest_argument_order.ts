function collect(...values: number[]): string { return values.join(","); }
const values = [1, 2];
let trace = "";
function spread(): number[] { trace += "s"; return values; }
function change(): number { trace += "c"; values[0] = 9; return 3; }
console.log(collect(0, ...spread(), change(), ...values, 4));
console.log(trace);
const callback: (...values: number[]) => string = collect;
console.log(callback(...values, 5));
const fixed: (a: number, b: number) => string = collect;
const pair: [number, number] = [6, 7];
console.log(fixed(...pair));
let chosen = (value: number): number => value + 1;
function replace(): number { chosen = (value: number): number => value * 2; return 5; }
console.log(chosen(replace()), chosen(5));
let order = "";
function first(): number { order += "a"; return 1; }
function tupleSpread(): [number, number] { order += "t"; return [2, 3]; }
function last(): number { order += "z"; return 4; }
console.log(callback(first(), ...tupleSpread(), last()), order);
function empty(): [] { order += "e"; return []; }
console.log(callback(first(), ...empty(), last()), order);
const mutable: [number, number] = [5, 6];
function mutateTuple(): number { mutable[0] = 99; return 7; }
console.log(callback(...mutable, mutateTuple()), mutable[0]);
