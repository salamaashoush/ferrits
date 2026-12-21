// Every member of the surface a program can reach, as the engine running this
// has it: the ECMAScript intrinsics, node's builtin modules member by member,
// and the globals node adds beside the language.
//
// Run under node and under bun. The ECMAScript half is taken from both and
// unioned, because no single engine is the standard: node 26.8.1 has neither
// `Math.sumPrecise` nor `Iterator.zip`, both of which are finished proposals,
// and a ledger built from node alone would report two members of the standard
// as though they did not exist. The node half is taken from node alone, node
// being the standard for its own API; under bun it is not emitted.
//
// The output is JSON on stdout: the engine's name and version, and one entry
// per member carrying the realm it was found in (`ecmascript` or `node`), the
// surface it is on, its name, and whether it is callable, a class, a value or
// an accessor. That last is what tells a property from a method and a class
// from a function, which decides the shape of the probe written for it.

import { createRequire, builtinModules } from 'node:module';

const BUN = typeof globalThis.Bun !== 'undefined';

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

// `Intl` is the same shape as `Temporal`, a namespace holding constructors.
const INTL = [
  'NumberFormat', 'DateTimeFormat', 'Collator', 'PluralRules', 'ListFormat',
  'RelativeTimeFormat', 'DisplayNames', 'Segmenter', 'Locale', 'DurationFormat',
];

// The language's global functions, which the API table holds under the empty
// surface.
const GLOBALS = [
  'parseInt', 'parseFloat', 'isNaN', 'isFinite', 'encodeURI',
  'encodeURIComponent', 'decodeURI', 'decodeURIComponent', 'structuredClone',
  'queueMicrotask', 'eval',
];

// Everything above, plus the names that are the language's and not node's,
// so the walk over `globalThis` below knows what is left over.
const ES_NAMES = new Set([
  ...INTRINSICS, 'Temporal', 'Intl', ...GLOBALS,
  'globalThis', 'undefined', 'NaN', 'Infinity', 'escape', 'unescape', 'global',
]);

// `length`, `name` and `prototype` are on every function and say nothing about
// the surface; `caller` and `arguments` are the poisoned pair; `default` and
// `__esModule` are the module wrapper's.
const SKIP = new Set([
  'length', 'name', 'prototype', 'constructor', 'caller', 'arguments',
  'default', '__esModule',
]);

const out = [];

// Reading a property to learn whether it is callable runs its getter, and a
// getter on an unrelated prototype throws rather than answering. The
// descriptor says what is wanted without calling anything.
function kindOf(holder, key) {
  const d = Object.getOwnPropertyDescriptor(holder, key);
  if (!d) return 'missing';
  if (d.get || d.set) return 'accessor';
  const v = d.value;
  if (typeof v !== 'function') return 'value';
  // A class is a function whose prototype has members of its own, or one node
  // spells with a capital, which is how `fs.Stats` and `net.Socket` read even
  // where the prototype is thin. The intrinsics are walked by name and never
  // ask this.
  const proto = v.prototype;
  const own = proto ? Object.getOwnPropertyNames(proto).filter((n) => n !== 'constructor') : [];
  if (own.length > 0 || (/^[A-Z]/.test(String(key)) && proto)) return 'class';
  return 'method';
}

function walkFlat(realm, surface, holder) {
  if (holder === undefined || holder === null) return;
  for (const key of Object.getOwnPropertyNames(holder)) {
    if (SKIP.has(key)) continue;
    const kind = kindOf(holder, key);
    out.push({ realm, surface, name: key, kind });
  }
  for (const sym of Object.getOwnPropertySymbols(holder)) {
    if (internalSymbol(sym)) continue;
    out.push({ realm, surface, name: String(sym), kind: kindOf(holder, sym), symbol: true });
  }
}

// Only a well-known symbol is API. `Symbol(kNewListener)` and
// `Symbol(nodejs.util.inspect.custom)` are node's own plumbing.
function internalSymbol(sym) {
  return !String(sym).startsWith('Symbol(Symbol.');
}

// ---------------------------------------------------------------- ECMAScript

for (const n of INTRINSICS) {
  const C = globalThis[n];
  if (C === undefined) continue;
  walkFlat('ecmascript', n, C);
  if (C.prototype) walkFlat('ecmascript', `${n}.prototype`, C.prototype);
}

if (typeof globalThis.Temporal === 'object' && globalThis.Temporal !== null) {
  walkFlat('ecmascript', 'Temporal', globalThis.Temporal);
  for (const n of TEMPORAL) {
    const C = globalThis.Temporal[n];
    if (C === undefined) continue;
    walkFlat('ecmascript', `Temporal.${n}`, C);
    if (C.prototype) walkFlat('ecmascript', `Temporal.${n}.prototype`, C.prototype);
  }
}

if (typeof globalThis.Intl === 'object' && globalThis.Intl !== null) {
  walkFlat('ecmascript', 'Intl', globalThis.Intl);
  for (const n of INTL) {
    const C = globalThis.Intl[n];
    if (C === undefined) continue;
    walkFlat('ecmascript', `Intl.${n}`, C);
    if (C.prototype) walkFlat('ecmascript', `Intl.${n}.prototype`, C.prototype);
  }
}

for (const g of GLOBALS) {
  if (g in globalThis) {
    out.push({ realm: 'ecmascript', surface: '', name: g, kind: typeof globalThis[g] === 'function' ? 'method' : 'value' });
  }
}

// ---------------------------------------------------------------------- node

if (!BUN) {
  const require = createRequire(import.meta.url);

  // `node:ffi` is behind `--experimental-ffi` in node 26 and is not in
  // `builtinModules` without it; the ledger runs this file twice, once with
  // the flag, and unions the two. `sys` and `constants` are left out: both are
  // deprecated aliases (DEP0025, DEP0008) of surfaces walked under their own
  // names, and listing them would count `node:util` twice.
  const MODULES = builtinModules
    .filter((m) => !m.startsWith('_') && m !== 'sys' && m !== 'constants')
    .concat(process.execArgv.includes('--experimental-ffi') ? ['node:ffi'] : []);

  // `stream.Stream.Stream` is `stream.Stream`, and `Module.Module` is
  // `Module`: node aliases a class onto itself, so a walk that followed every
  // class member would never end. An object is walked once, under the first
  // name it was reached by.
  const seen = new WeakSet();

  // A plain object worth walking into: a namespace of constants or functions
  // rather than an instance of something.
  function isNamespace(v) {
    if (v === null || typeof v !== 'object') return false;
    const p = Object.getPrototypeOf(v);
    return p === Object.prototype || p === null;
  }

  // Data objects whose own keys are host/build metadata rather than API
  // namespaces: `process.config` holds Node's C++/GYP compile-time build flags
  // (~145 keys varying by OS and build options) and `process.release` holds
  // Node's binary download metadata. Treat each as a single value property on
  // `node:process`, like `process.env`.
  const NO_RECURSE = new Set(['node:process.config', 'node:process.release']);

  function walk(surface, holder, depth) {
    if (holder === undefined || holder === null) return;
    if (typeof holder === 'object' || typeof holder === 'function') {
      if (seen.has(holder)) return;
      seen.add(holder);
    }
    for (const key of Object.getOwnPropertyNames(holder)) {
      if (SKIP.has(key) || key.startsWith('_')) continue;
      const kind = kindOf(holder, key);
      out.push({ realm: 'node', surface, name: key, kind });
      if (kind === 'class' && depth < 2) {
        const C = holder[key];
        walk(`${surface}.${key}`, C, depth + 1);
        if (C.prototype) walk(`${surface}.${key}.prototype`, C.prototype, depth + 1);
      } else if (kind === 'value' && depth < 2) {
        let v;
        try { v = holder[key]; } catch { continue; }
        if (isNamespace(v) && Object.getOwnPropertyNames(v).length > 0 && !NO_RECURSE.has(`${surface}.${key}`)) {
          // The namespace's members are the rows; the object itself is not one.
          out.pop();
          walk(`${surface}.${key}`, v, depth + 1);
        }
      }
    }
    for (const sym of Object.getOwnPropertySymbols(holder)) {
      if (internalSymbol(sym)) continue;
      out.push({ realm: 'node', surface, name: String(sym), kind: kindOf(holder, sym), symbol: true });
    }
  }

  // The globals node adds, walked before the modules so that a class both
  // export (`URL` is `node:url`'s and the global's) is filed under the global
  // spelling, which is the one a Web API reader looks for; the module then
  // lists the class by name and not its members a second time. A class
  // contributes its statics under its own name and its instance surface under
  // `.prototype`; an object (`process`, `console`, `performance`, `crypto`,
  // `navigator`) contributes its members under its own name.
  for (const g of Object.getOwnPropertyNames(globalThis)) {
    if (ES_NAMES.has(g) || g.startsWith('_') || MODULES.includes(g)) continue;
    if (['require', 'module', 'exports', '__filename', '__dirname'].includes(g)) continue;
    const kind = kindOf(globalThis, g);
    out.push({ realm: 'node', surface: 'globals', name: g, kind });
    let v;
    try { v = globalThis[g]; } catch { continue; }
    if (kind === 'class') {
      walk(g, v, 1);
      if (v.prototype) walk(`${g}.prototype`, v.prototype, 1);
    } else if (kind === 'value' && v !== null && typeof v === 'object') {
      walk(g, v, 1);
    }
  }

  for (const m of MODULES) {
    let ns;
    try {
      ns = require(m);
    } catch {
      continue;
    }
    const surface = m.startsWith('node:') ? m : `node:${m}`;
    // A module whose export is itself callable, the way `node:test` is the
    // `test` function, is a member under an empty name as well as a namespace.
    if (typeof ns === 'function') {
      out.push({ realm: 'node', surface, name: '', kind: 'method', callable_module: true });
    }
    walk(surface, ns, 0);
  }
}

const engine = BUN
  ? `bun ${globalThis.Bun.version}`
  : `node ${globalThis.process.versions.node}`;

console.log(JSON.stringify({ engine, members: out }, null, 0));
