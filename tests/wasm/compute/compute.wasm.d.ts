// What `tsc` reads for `./compute.wasm`, which is the module's own type
// section written out. This compiler reads the binary instead and would
// refuse a signature that disagreed, so the two cannot drift silently.
export function add(a: number, b: number): number;
export function fib(n: number): number;
export function triangle(n: number): bigint;
export function mix64(x: bigint): bigint;
export function pick(n: number): number;
export function folded(a: number, b: number): number;
export function squaref32(x: number): number;
export function bump(): number;
export function getRatio(): number;
export function via(slot: number, x: number): number;
export function countdown(n: number, acc: bigint): bigint;
export const counter: number;
export const ratio: number;
