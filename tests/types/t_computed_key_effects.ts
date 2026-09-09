let order = "";
const value = { count: 1 };
function object() { order += "o"; return value; }
function key(): "count" { order += "k"; return "count"; }
function right() { order += "r"; return 2; }
object()[key()] = right();
console.log(order, value.count);
order = "";
object()[key()] += right();
console.log(order, value.count);
order = "";
console.log(object()[key()], order);
let calls = 0;
function throwingKey(): "count" { calls++; throw new Error("key"); }
try { value[throwingKey()] = right(); } catch { console.log("caught", calls); }
console.log(value.count);
