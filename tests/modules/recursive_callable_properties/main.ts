import type { Derived, Bottom, Text } from './types.ts';
function view(value: Text): Bottom<string, Text> { return value; }
const f: Derived = Object.assign((n: number): number => n + 1, { next: undefined });
f.next = f;
console.log(f.next!(1));
f.next = undefined;
