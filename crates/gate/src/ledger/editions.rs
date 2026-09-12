//! Which proposal each ECMAScript member came from, and which edition shipped
//! it.
//!
//! ES2026 follows the published edition's introduction, not the expected
//! publication years in `finished-proposals.md`. Source provenance and the
//! distinction between member availability and semantics are in
//! `docs/design/ecmascript.md`.
//!
//! ES2027 is cumulative, so both years are kept countable here rather than
//! merged. "The ES2026 seven" is a claim someone will want to check, and this
//! is what they check it against. Everything before ES2026 is one edition here,
//! `ES2025 and earlier`, because the ledger's question about it is the same
//! for every member: is it built.

/// A proposal, its published or expected edition year, and the members it adds.
///
/// Temporal's own surfaces come from the engine dump. Its row names only
/// additions to existing surfaces.
pub const PROPOSALS: &[(&str, u16, &[&str])] = &[
    (
        "Upsert",
        2026,
        &[
            "Map.prototype.getOrInsert",
            "Map.prototype.getOrInsertComputed",
            "WeakMap.prototype.getOrInsert",
            "WeakMap.prototype.getOrInsertComputed",
        ],
    ),
    ("JSON.parse source text access", 2026, &["JSON.rawJSON", "JSON.isRawJSON"]),
    ("Iterator Sequencing", 2026, &["Iterator.concat"]),
    (
        "Uint8Array to/from Base64",
        2026,
        &[
            "Uint8Array.fromBase64",
            "Uint8Array.fromHex",
            "Uint8Array.prototype.toBase64",
            "Uint8Array.prototype.toHex",
            "Uint8Array.prototype.setFromBase64",
            "Uint8Array.prototype.setFromHex",
        ],
    ),
    ("Math.sumPrecise", 2026, &["Math.sumPrecise"]),
    ("Error.isError", 2026, &["Error.isError"]),
    ("Array.fromAsync", 2026, &["Array.fromAsync"]),
    (
        "Explicit Resource Management",
        2027,
        &[
            "Symbol.dispose",
            "Symbol.asyncDispose",
            "SuppressedError.prototype.message",
            "DisposableStack.prototype.disposed",
            "DisposableStack.prototype.Symbol(Symbol.dispose)",
            "DisposableStack.prototype.Symbol(Symbol.toStringTag)",
            "DisposableStack.prototype.use",
            "DisposableStack.prototype.adopt",
            "DisposableStack.prototype.defer",
            "DisposableStack.prototype.move",
            "DisposableStack.prototype.dispose",
            "AsyncDisposableStack.prototype.use",
            "AsyncDisposableStack.prototype.adopt",
            "AsyncDisposableStack.prototype.defer",
            "AsyncDisposableStack.prototype.move",
            "AsyncDisposableStack.prototype.disposeAsync",
            "AsyncDisposableStack.prototype.disposed",
            "AsyncDisposableStack.prototype.Symbol(Symbol.asyncDispose)",
            "AsyncDisposableStack.prototype.Symbol(Symbol.toStringTag)",
        ],
    ),
    ("Atomics.pause", 2027, &["Atomics.pause"]),
    ("Joint Iteration", 2027, &["Iterator.zip", "Iterator.zipKeyed"]),
    ("Temporal", 2027, &["Date.prototype.toTemporalInstant"]),
];

/// What no probe over the intrinsics can see: the language itself.
///
/// A syntax feature has no member to enumerate, so each is asked for by
/// writing the program that needs it, one per feature the editions added,
/// from ES2015 to the current proposals. Each is `(edition year, proposal or
/// feature name, case name, source)`, and the source is strict TypeScript a
/// program would write. `SuppressedError`'s `error` and `suppressed` are here
/// too, being own properties of the instance the engine dump walks past.
pub const SYNTAX: &[(u16, &str, &str, &str)] = &[
    // ES2015
    (2015, "classes", "class with a constructor and a method", "class P { constructor(public x: number) {} d(): number { return this.x * 2; } }\nconsole.log(new P(2).d());\n"),
    (2015, "classes", "class inheritance and super", "class A { v(): number { return 1; } }\nclass B extends A { v(): number { return super.v() + 1; } }\nconsole.log(new B().v());\n"),
    (2015, "classes", "getters and setters", "class C { #n = 0; get n(): number { return this.#n; } set n(v: number) { this.#n = v; } }\nconst c = new C(); c.n = 3; console.log(c.n);\n"),
    (2015, "classes", "static members", "class S { static k = 2; static f(): number { return S.k; } }\nconsole.log(S.f());\n"),
    (2015, "arrow functions", "arrow function capturing a variable", "const k = 2;\nconst f = (x: number): number => x * k;\nconsole.log(f(3));\n"),
    (2015, "template literals", "template literal with substitutions", "const n = 3;\nconsole.log(`n is ${n} and ${n * 2}`);\n"),
    (2015, "template literals", "tagged template", "function tag(s: TemplateStringsArray, ...v: number[]): string { return s.raw.join(\"|\") + v.length; }\nconsole.log(tag`a${1}b${2}c`);\n"),
    (2015, "destructuring", "array destructuring", "const [a, , b = 5] = [1, 2];\nconsole.log(a, b);\n"),
    (2015, "destructuring", "object destructuring with rename and default", "const { x, y: z = 9 } = { x: 1 } as { x: number; y?: number };\nconsole.log(x, z);\n"),
    (2015, "destructuring", "destructuring a parameter", "function f({ a, b }: { a: number; b: string }): string { return b + a; }\nconsole.log(f({ a: 1, b: \"x\" }));\n"),
    (2015, "default parameters", "default parameter", "function f(a: number, b = 10): number { return a + b; }\nconsole.log(f(1), f(1, 2));\n"),
    (2015, "rest and spread", "rest parameter", "function sum(...xs: number[]): number { return xs.reduce((a, b) => a + b, 0); }\nconsole.log(sum(1, 2, 3));\n"),
    (2015, "rest and spread", "spread of an array literal", "const a = [1, 2];\nconst b = [0, ...a, 3];\nconsole.log(b.length);\n"),
    (2015, "rest and spread", "spread of a tuple into a call", "function f(a: number, b: number): number { return a + b; }\nconst t: [number, number] = [1, 2];\nconsole.log(f(...t));\n"),
    (2015, "let and const", "block scoping", "let x = 1;\n{ let x = 2; console.log(x); }\nconsole.log(x);\n"),
    (2015, "for-of", "for-of over an array and a string", "for (const c of \"ab\") console.log(c);\nfor (const n of [1, 2]) console.log(n);\n"),
    (2015, "generators", "generator function and yield", "function* g(): Generator<number> { yield 1; yield 2; }\nfor (const v of g()) console.log(v);\n"),
    (2015, "generators", "yield* delegation", "function* a(): Generator<number> { yield 1; }\nfunction* b(): Generator<number> { yield* a(); yield 2; }\nconsole.log([...b()].length);\n"),
    (2015, "modules", "import and export", "import { join } from \"node:path\";\nexport const p = join(\"a\", \"b\");\nconsole.log(p);\n"),
    (2015, "object literals", "computed property name and shorthand", "const k = \"a\";\nconst v = 1;\nconst o = { [k]: 2, v };\nconsole.log(o.v);\n"),
    (2015, "object literals", "method shorthand", "const o = { m(): number { return 1; } };\nconsole.log(o.m());\n"),
    (2015, "number literals", "binary and octal literals", "console.log(0b101 + 0o17);\n"),
    (2015, "symbols", "Symbol as a value", "const s = Symbol(\"k\");\nconsole.log(typeof s);\n"),
    (2015, "iteration protocol", "a class that is iterable", "class R { *[Symbol.iterator](): Generator<number> { yield 1; yield 2; } }\nfor (const v of new R()) console.log(v);\n"),
    (2015, "new.target", "new.target in a constructor", "class A { constructor() { console.log(new.target === A); } }\nnew A();\n"),
    // ES2016
    (2016, "exponentiation operator", "**", "console.log(2 ** 10, (-2) ** 3);\n"),
    // ES2017
    (2017, "async functions", "async and await", "async function f(): Promise<number> { return 1; }\nasync function g(): Promise<void> { console.log(await f()); }\nawait g();\n"),
    (2017, "async functions", "async arrow", "const f = async (x: number): Promise<number> => x + 1;\nconsole.log(await f(1));\n"),
    (2017, "trailing commas", "trailing comma in parameters and arguments", "function f(a: number, b: number,): number { return a + b; }\nconsole.log(f(1, 2,));\n"),
    // ES2018
    (2018, "async iteration", "for await over an async generator", "async function* g(): AsyncGenerator<number> { yield 1; yield 2; }\nfor await (const v of g()) console.log(v);\n"),
    (2018, "object rest and spread", "object spread and rest", "const a = { x: 1, y: 2 };\nconst b = { ...a, z: 3 };\nconst { x, ...rest } = b;\nconsole.log(x, Object.keys(rest).length);\n"),
    (2018, "regexp", "named capture groups", "const m = /(?<y>\\d{4})-(?<m>\\d{2})/.exec(\"2026-09\");\nconsole.log(m?.groups?.y);\n"),
    (2018, "regexp", "lookbehind", "console.log(/(?<=\\$)\\d+/.test(\"$12\"));\n"),
    (2018, "regexp", "dotAll flag", "console.log(/a.b/s.test(\"a\\nb\"));\n"),
    (2018, "regexp", "unicode property escapes", "console.log(/\\p{L}+/u.test(\"héllo\"));\n"),
    // ES2019
    (2019, "optional catch binding", "catch without a binding", "try { throw new Error(\"x\"); } catch { console.log(\"caught\"); }\n"),
    (2019, "JSON superset", "line separator in a string literal", "console.log(\"a\\u2028b\".length);\n"),
    // ES2020
    (2020, "optional chaining", "?. on a nullable", "const o: { a?: { b: number } } = {};\nconsole.log(o.a?.b);\n"),
    (2020, "nullish coalescing", "??", "const v: number | null = null;\nconsole.log(v ?? 7);\n"),
    (2020, "BigInt", "bigint literals and arithmetic", "const n = 2n ** 64n + 1n;\nconsole.log(n);\n"),
    (2020, "dynamic import", "import() of a literal specifier", "const m = await import(\"node:path\");\nconsole.log(m.join(\"a\", \"b\"));\n"),
    (2020, "import.meta", "import.meta.url", "console.log(typeof import.meta.url);\n"),
    (2020, "globalThis", "globalThis as the global object", "console.log(typeof globalThis);\n"),
    (2020, "export * as ns", "namespace re-export", "export * as m from \"./m.ts\";\nimport { m as n } from \"./m.ts\";\nconsole.log(n);\n"),
    // ES2021
    (2021, "logical assignment", "&&=, ||= and ??=", "let a: number | null = null;\na ??= 1;\nlet b = 0;\nb ||= 2;\nlet c = 3;\nc &&= 4;\nconsole.log(a, b, c);\n"),
    (2021, "numeric separators", "1_000_000", "console.log(1_000_000 + 0xff_ff);\n"),
    // ES2022
    (2022, "class fields", "public and private fields", "class C { a = 1; #b = 2; sum(): number { return this.a + this.#b; } }\nconsole.log(new C().sum());\n"),
    (2022, "class fields", "private methods and static blocks", "class C { static n: number; static { C.n = 5; } #m(): number { return C.n; } get(): number { return this.#m(); } }\nconsole.log(new C().get());\n"),
    (2022, "class fields", "#x in obj", "class C { #x = 1; static has(o: object): boolean { return #x in o; } }\nconsole.log(C.has(new C()));\n"),
    (2022, "top-level await", "await at the top level of a module", "const v = await Promise.resolve(3);\nconsole.log(v);\n"),
    (2022, "regexp", "match indices flag d", "const m = /b/d.exec(\"ab\");\nconsole.log(m?.indices?.[0]?.[0]);\n"),
    (2022, "error cause", "new Error with a cause", "const e = new Error(\"outer\", { cause: new Error(\"inner\") });\nconsole.log((e.cause as Error).message);\n"),
    // ES2023
    (2023, "hashbang", "#! at the top of a file", "#!/usr/bin/env node\nconsole.log(1);\n"),
    (2023, "symbols as WeakMap keys", "a symbol key in a WeakMap", "const w = new WeakMap<symbol, number>();\nconst k = Symbol(\"k\");\nw.set(k, 1);\nconsole.log(w.get(k));\n"),
    // ES2024
    (2024, "regexp", "unicode sets flag v", "console.log(/[\\p{L}--[a-z]]/v.test(\"A\"));\n"),
    // ES2025
    (2025, "regexp", "pattern modifiers (?i:)", "console.log(/(?i:a)b/.test(\"Ab\"), /(?i:a)b/.test(\"AB\"));\n"),
    (2025, "regexp", "duplicate named groups", "console.log(/(?<n>a)|(?<n>b)/.exec(\"b\")?.groups?.n);\n"),
    (2025, "import attributes", "import of a JSON module", "import data from \"./data.json\" with { type: \"json\" };\nconsole.log(typeof data);\n"),
    (2026, "JSON.parse source text access", "JSON.parse reviver source context", "JSON.parse(\"9007199254740993\", (key: string, value: unknown, context: { source?: string }): unknown => { console.log(key, context.source); return value; });\n"),
    // ES2027
    (2027, "Explicit Resource Management", "using", "class R { [Symbol.dispose]() {} }\nfunction f() { using r = new R(); void r; }\nf();\n"),
    (2027, "Explicit Resource Management", "await using", "class A { async [Symbol.asyncDispose]() {} }\nasync function f() { await using a = new A(); void a; }\nvoid f();\n"),
    (2027, "Explicit Resource Management", "new SuppressedError", "const e = new SuppressedError(1, 2, \"m\");\nconsole.log(e.error, e.suppressed);\n"),
];

/// The edition a fully qualified member belongs to, and its proposal, where
/// one of the proposals above names it or it is Temporal's.
pub fn edition_of(qualified: &str) -> Option<(u16, &'static str)> {
    for (proposal, year, names) in PROPOSALS {
        if names.contains(&qualified) {
            return Some((*year, proposal));
        }
    }
    if qualified == "Temporal" || qualified.starts_with("Temporal.") {
        return Some((2027, "Temporal"));
    }
    None
}

/// The edition word the report groups by.
pub fn edition_label(year: Option<u16>) -> String {
    match year {
        Some(y) => format!("ES{y}"),
        None => "standard library through ES2025".to_string(),
    }
}
