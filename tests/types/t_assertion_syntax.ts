const items = <const>[1, 'text'];
const value = <unknown>new Error('owned');
console.log(items[0], items[1], (<Error>value).message);
function make(text: string): () => string { return () => text; }
const fn = make('captured');
const view = <{ key: string }><any>fn;
view.key = 'service';
console.log(fn(), view.key, typeof view, (<any>view) === fn);
function erased<T>(item: T): T { return <T><unknown>item; }
function optional(item?: number): number { return <number>item; }
const records = <const>{ one: 'one', two: 'two' };
const read = <() => string>(() => records.two);
console.log(erased('generic'), optional(42), read());
const key = <const>'make';
(<any>view)[key] = () => view.key;
const callback = <() => string>(<any>view)[key];
console.log(callback());
