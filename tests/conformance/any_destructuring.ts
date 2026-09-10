export {};

const pair = ([key, value]: any): void => { console.log(key, value); };
const tuple: readonly [number, string] = [1.5, "sashoush"];
pair(tuple);
pair([1.5, 2.5]);
pair([false, true]);
pair(["sashoush", "value"]);
pair("a\u{1D11E}z");

function* values(): Generator<number> {
  try { yield 3.5; yield 4.5; yield 5.5; }
  finally { console.log("closed"); }
}
const source = values();
pair(source);
console.log(source.next().done);

function rest([head, , ...tail]: any): void { console.log(head, tail); }
rest(values());
rest(tuple);
rest([1, 2, 3, 4]);

const iterator = Iterator.from([10, 20, 30]);
pair(iterator);
console.log(iterator.next().value);

function defaulted([first = 42, second = 99]: any): void { console.log(first, second); }
const absent: readonly [null, undefined] = [null, undefined];
defaulted(absent);
defaulted([]);

pair(new Uint8Array([7, 8, 9]));
pair(new Float64Array([1.25, 2.75]));
pair(new Set([11, 22, 33]));
pair(new Map([["sashoush", 1], ["value", 2]]));

const changing = new Set<number | undefined>([undefined, 2, 3]);
function mutateSet(): number {
  changing.delete(2);
  changing.add(4);
  return 1;
}
function observeSet([head = mutateSet(), ...tail]: any): void { console.log(head, tail); }
observeSet(changing);

const clearing = new Set<number | undefined>([undefined, 2]);
function clearSet(): number {
  clearing.clear();
  clearing.add(5);
  clearing.add(6);
  return 1;
}
function observeClear([head = clearSet(), ...tail]: any): void { console.log(head, tail); }
observeClear(clearing);

const optionalNumbers: (number | null | undefined)[] = [undefined, null, 0, 1.5];
rest(optionalNumbers);
const distinct = new Set<number | null | undefined>([undefined, null, NaN, -0, 0, NaN]);
console.log(distinct.size, distinct.has(undefined), distinct.has(null), distinct.has(NaN), distinct.has(0));
rest(distinct);

const ownedMap = new Map<string, string>();
ownedMap.set(["sashoush", "key"].join("-"), ["owned", "value"].join("-"));
pair(ownedMap);
console.log(ownedMap.get("sashoush-key"));
pair(new Set([false, true]));

const compacting = new Set<number | undefined>([undefined, 1, 2, 3, 4, 5, 6, 7]);
function compactSet(): number {
  for (let i = 1; i < 8; i++) compacting.delete(i);
  compacting.add(8);
  compacting.add(9);
  return 0;
}
function observeCompact([head = compactSet(), ...tail]: any): void { console.log(head, tail); }
observeCompact(compacting);

class Values {
  *[Symbol.iterator](): Generator<string> {
    try {
      yield ["sashoush", "first"].join("-");
      yield "second";
      yield "third";
    } finally { console.log("custom closed"); }
  }
}
pair(new Values());

function raise(): number { throw "default failure"; }
function* missing(): Generator<number | undefined> {
  try { yield undefined; yield 2; }
  finally { console.log("missing closed"); }
}
function throwingDefault([value = raise()]: any): void { console.log(value); }
const failed = missing();
try { throwingDefault(failed); } catch (error) { console.log(error); }
console.log(failed.next().done);
try { pair(1); } catch (error) { console.log(error instanceof TypeError); }
try { pair(null); } catch (error) { console.log(error instanceof TypeError); }

const first = ([value]: any): any => value;
const ownedTuple: readonly [string] = [["kept", "alive"].join("-")];
console.log(first(ownedTuple), ownedTuple[0]);
