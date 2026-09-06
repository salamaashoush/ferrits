interface Callable { (value: number): number; label: string; }
const original = (value: number): number => value + 1;
const decorated = Object.assign(original, { label: "first" });
const view: Callable = decorated;
console.log(view(2), view.label, original === decorated);
view.label = "second";
console.log(decorated.label);

function named(value: number): number { return value * 2; }
const staticValue = Object.assign(named, { label: "static", count: 1 });
console.log(staticValue(4), staticValue.label, named === staticValue);
staticValue.count = 5;
staticValue.count += 2;
staticValue.count **= 2;
console.log(staticValue.count);

interface Adapted { (value: number, ...rest: number[]): number; label: string; }
const adapted: Adapted = decorated;
console.log(adapted(5, 7, 9), adapted.label, adapted === decorated);
adapted.label = "adapted";
adapted.label += "!";
console.log(decorated.label);

const methods = Object.assign((value: number): number => value, {
  invoke: (value: string): string => value + "!"
});
console.log(methods.invoke("property"));

interface Optional { (): number; label?: string; invoke?: () => number; count?: number; }
function invokeOptional(value: Optional): number | undefined { return value.invoke?.(); }
const optional: Optional = (): number => 1;
console.log(optional.label === undefined, optional.count === undefined);
console.log(invokeOptional(optional));
optional.invoke = (): number => 7;
console.log(invokeOptional(optional));
optional.invoke = undefined;
console.log(invokeOptional(optional));
optional.count = 3;
console.log(optional.count);

const absent: { label?: string } = {};
Object.assign(decorated, absent);
console.log(decorated.label);
const withMissing = Object.assign((): number => 4, absent);
console.log(withMissing(), withMissing.label === undefined);
