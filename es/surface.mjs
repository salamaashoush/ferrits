// Every own property of the ECMAScript intrinsics, as the engine running this
// has them.
//
// Run under more than one engine and unioned, which is the point: no single
// engine is the standard. node 26.8.1 has no `Math.sumPrecise` and no
// `Iterator.zip`, both of which are finished proposals, so a ledger built from
// node alone would report two members of the standard as if they did not exist.
// bun 1.4.0 has all of both editions and is the other half of the answer.
//
// The output is JSON on stdout: the engine's name and version, and one entry
// per member carrying the surface it is on and whether it is callable. That
// last is what tells a property from a method, which decides the shape of the
// probe `ledger.py` writes for it.

const INTRINSICS = [
  'Object', 'Function', 'Boolean', 'Symbol', 'Error', 'EvalError', 'RangeError',
  'ReferenceError', 'SyntaxError', 'TypeError', 'URIError', 'AggregateError',
  'SuppressedError', 'Number', 'BigInt', 'Math', 'Date', 'String', 'RegExp',
  'Array', 'Int8Array', 'Uint8Array', 'Uint8ClampedArray', 'Int16Array',
  'Uint16Array', 'Int32Array', 'Uint32Array', 'Float16Array', 'Float32Array',
  'Float64Array', 'BigInt64Array', 'BigUint64Array', 'Map', 'Set', 'WeakMap',
  'WeakSet', 'WeakRef', 'FinalizationRegistry', 'ArrayBuffer',
  'SharedArrayBuffer', 'DataView', 'Atomics', 'JSON', 'Promise', 'Reflect',
  'Proxy', 'Iterator', 'DisposableStack', 'AsyncDisposableStack',
];

// Temporal's namespace is a tree rather than a constructor, so it is walked by
// name: each of these is a surface of its own in the API table too.
const TEMPORAL = [
  'Now', 'Instant', 'Duration', 'PlainDate', 'PlainTime', 'PlainDateTime',
  'PlainYearMonth', 'PlainMonthDay', 'ZonedDateTime',
];

// `Intl` is the same shape as `Temporal`, a namespace holding constructors,
// and each of them is a surface of its own in the API table too.
const INTL = [
  'NumberFormat', 'DateTimeFormat', 'Collator', 'PluralRules', 'ListFormat',
  'RelativeTimeFormat', 'DisplayNames', 'Segmenter', 'Locale', 'DurationFormat',
];

const GLOBALS = [
  'parseInt', 'parseFloat', 'isNaN', 'isFinite', 'encodeURI',
  'encodeURIComponent', 'decodeURI', 'decodeURIComponent', 'structuredClone',
  'queueMicrotask', 'eval',
];

// `length`, `name` and `prototype` are on every function and say nothing about
// the surface; `caller` and `arguments` are the poisoned pair.
const SKIP = new Set(['length', 'name', 'prototype', 'constructor', 'caller', 'arguments']);

const out = [];

// Reading a property to learn whether it is callable runs its getter, and a
// getter on an unrelated prototype throws rather than answering. The
// descriptor says what is wanted without calling anything.
function kindOf(holder, key) {
  const d = Object.getOwnPropertyDescriptor(holder, key);
  if (!d) return 'missing';
  if (d.get || d.set) return 'accessor';
  return typeof d.value === 'function' ? 'method' : 'value';
}

function walk(surface, holder) {
  if (holder === undefined || holder === null) return;
  for (const key of Object.getOwnPropertyNames(holder)) {
    if (SKIP.has(key)) continue;
    out.push({ surface, name: key, kind: kindOf(holder, key) });
  }
  for (const sym of Object.getOwnPropertySymbols(holder)) {
    out.push({ surface, name: String(sym), kind: kindOf(holder, sym), symbol: true });
  }
}

for (const n of INTRINSICS) {
  const C = globalThis[n];
  if (C === undefined) continue;
  walk(n, C);
  if (C.prototype) walk(`${n}.prototype`, C.prototype);
}

if (typeof globalThis.Temporal === 'object' && globalThis.Temporal !== null) {
  walk('Temporal', globalThis.Temporal);
  for (const n of TEMPORAL) {
    const C = globalThis.Temporal[n];
    if (C === undefined) continue;
    walk(`Temporal.${n}`, C);
    if (C.prototype) walk(`Temporal.${n}.prototype`, C.prototype);
  }
}

if (typeof globalThis.Intl === 'object' && globalThis.Intl !== null) {
  walk('Intl', globalThis.Intl);
  for (const n of INTL) {
    const C = globalThis.Intl[n];
    if (C === undefined) continue;
    walk(`Intl.${n}`, C);
    if (C.prototype) walk(`Intl.${n}.prototype`, C.prototype);
  }
}

// The global functions, which the API table holds under the empty surface.
for (const g of GLOBALS) {
  if (g in globalThis) out.push({ surface: '', name: g, kind: typeof globalThis[g] === 'function' ? 'method' : 'value' });
}

const engine = typeof globalThis.Bun !== 'undefined'
  ? `bun ${globalThis.Bun.version}`
  : `node ${globalThis.process.versions.node}`;

console.log(JSON.stringify({ engine, members: out }, null, 0));
