function Base() {}
const original: any = Base.prototype;
console.log(typeof original, original === Base.prototype);
const replacement = { value: 42 };
Base.prototype = replacement;
console.log(Base.prototype === replacement, Base.prototype === original);
const alias = Base;
console.log(alias.prototype === Base.prototype);

const record = original as Record<string, unknown>;
console.log(record["constructor"] === Base);
console.log(Object.keys(record), Object.values(record), Object.entries(record));
console.log(Object.getOwnPropertyNames(record));
console.log(JSON.stringify(record));
const arrow = () => 1;
console.log(typeof (arrow as any).prototype);
const expression = function () {};
console.log(typeof expression.prototype, expression.prototype === expression.prototype);

console.log(Object.hasOwn(Base, "prototype"), Object.hasOwn(arrow, "prototype"));
record["constructor"] = replacement;
console.log(record["constructor"] === replacement, Object.keys(record));
Base["prototype"] = original;
console.log(Base["prototype"] === original);
const methods = { method() {} };
console.log(typeof (methods.method as any).prototype);

function make() { return function () {}; }
const left = make();
const right = make();
console.log(left.prototype === right.prototype);
function* generate(): Generator<number> { yield 1; }
console.log(typeof generate.prototype, Object.getOwnPropertyNames(generate.prototype as Record<string, unknown>));
