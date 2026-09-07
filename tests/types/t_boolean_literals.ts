function truth(value: true): true { return value; }
function falsity(value: false): false { return value; }
const direct: true = true;
const optional: { done?: false } = { done: false };
const absent: { done?: false } = {};
const pair: [true, false] = [true, false];
function flag(value: true | false): boolean { return value; }
function optionalTruth(value: true | undefined): boolean { return value ?? false; }
console.log(truth(true), falsity(false), direct);
console.log(optional.done, absent.done, pair[0], pair[1]);
console.log(flag(true), flag(false), optionalTruth(true), optionalTruth(undefined));
let mutable = true;
mutable = false;
console.log(mutable);
export {};
