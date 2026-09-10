export {};

function has(value: Function, key: string): boolean { return key in value; }
function own(value: Function, key: string): boolean { return Object.hasOwn(value, key); }
function child(): number { return 7; }
const arrow = (): number => 1;
async function asynchronous(): Promise<number> { return 1; }
function* generator(): Generator<number> { yield 1; }
console.log(has(child, "prototype"), has(arrow, "prototype"), has(asynchronous, "prototype"), has(generator, "prototype"));
console.log(own(child, "name"), own(child, "length"), own(child, "caller"), own(child, "arguments"));
console.log(has(arrow, "call"), has(arrow, "apply"), has(arrow, "bind"), has(arrow, "toString"), has(arrow, "missing"));

const parent: { present?: unknown } = {};
Object.setPrototypeOf(child, parent);
console.log(has(child, "present"), has(child, "call"), has(child, "toString"));
parent.present = undefined;
console.log(has(child, "present"), own(child, "present"));
(child as any).present = undefined;
console.log(has(child, "present"), own(child, "present"));

function descendant(): number { return 2; }
Object.setPrototypeOf(descendant, child);
console.log(has(descendant, "present"), own(descendant, "present"));
Object.setPrototypeOf(child, null);
console.log(has(child, "toString"), has(child, "caller"), has(child, "arguments"), has(child, "name"));
console.log(has(descendant, "present"), has(descendant, "call"));

const record: Record<string, unknown> = { stored: undefined };
Object.setPrototypeOf(arrow, record);
console.log(has(arrow, "stored"), own(arrow, "stored"), has(arrow, "constructor"));
console.log(child(), descendant());
