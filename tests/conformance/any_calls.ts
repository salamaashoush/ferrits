function invoke(args: IArguments): unknown {
  return args[0](args[1]);
}

function forward(fn: (value: number) => number, value: number): unknown {
  return invoke(arguments);
}

function callAny(fn: any, value: any): any {
  return fn(value);
}

function pipeline(value: any, ...steps: any[]): any {
  for (const step of steps) value = step(value);
  return value;
}

function callUnion(fn: Function | any, value: number): any {
  return fn(value);
}

console.log(forward(value => value + 1, 41));
console.log(callAny((value: string) => value.toUpperCase(), "value"));
console.log(pipeline(10, (value: number) => value + 1, (value: number) => String(value)));
console.log(callUnion((value: number) => value * 2, 21));

const record: { value: any } = { value: "boxed" };
console.log(record.value, record);
const values: any[] = [1, "two", true];
console.log(values);
console.log(JSON.stringify(record), JSON.stringify(values));

const missing: Function = function (first: any, second: any): void {
  console.log(first, second, arguments.length);
};
missing(1);

let selected: any = (value: number): number => value + 0.25;
function replaceSelected(): number {
  selected = (value: number): number => value * 10;
  return 5;
}
console.log(selected(replaceSelected()) as number, selected(5) as number);

let extra = 0;
console.log(selected(2, extra += 1) as number, extra);
const withDefault: any = (value: number = 1.25): number => value + 0.5;
const withRest: any = (...values: number[]): number => values.reduce((sum, value) => sum + value, 0);
console.log(withDefault() as number, withDefault(undefined) as number, withRest(1.25, 2.5) as number);

let running: any;
function releaseDuringCall(value: number): () => number {
  return () => { running = null; return value + 0.25; };
}
running = releaseDuringCall(2.5);
console.log(running() as number, running);

function throwing(prefix: string): (ok: boolean) => string {
  return ok => { if (!ok) throw new Error(prefix); return prefix; };
}
const checked: any = throwing("checked");
console.log(checked(true) as string);
try {
  checked(false);
} catch (error) {
  console.log(error instanceof Error);
}

function extract(fn: unknown): () => number { return fn as () => number; }
let boxedFunction: unknown = releaseDuringCall(4.5);
const extracted = extract(boxedFunction);
boxedFunction = null;
console.log(extracted());

const invalid: any = 42;
try {
  invalid(extra += 1);
} catch (error) {
  console.log(error instanceof TypeError, extra);
}
