# Modules

A program is as many files as its imports reach, and `crates/ferrits/src/loader.rs`
is what turns an import specifier into another set of statements in the one
MIR module the whole program compiles to. The central decision is that every
specifier is resolved once, when the program is compiled, and the answer is
compiled in: there is no graph to walk at run time, so a native binary built
here starts at the fork-and-exec floor, and a specifier that names nothing
fails the build instead of a production process. Everything below follows from
that. A `.d.ts` is read for signatures and the `.js` beside it for code, a
`.json` file becomes a constant with a structural type, a cycle is allowed
where no module body reads across it and refused where one does, and a
specifier the compiler cannot see the value of is a compile error naming it.

## One program, one module

Whole-program compilation is what makes the static tier cost nothing. The
escape analysis, the representation fixpoint and the devirtualisation each need
to see every call site, so a second file has to be another set of statements in
the same MIR module rather than another object to link. On the way in, as the loader reads the entry and everything it reaches, two
identifier spaces become global. Node ids are renumbered in place, because every later pass treats a
node id as an opaque key and one renumbering makes `Analysis`'s node-keyed maps
well defined across files. Symbol ids are offset instead, at the two accessors
that read them, because a reference resolves through its file's own scoping
table and that table cannot be renumbered.

Two files may each declare a `parse` or a `Point`. They are two things and each
gets its own key; the first to claim a name keeps it, so a program of one file
emits exactly the IR it did before there was more than one.
`tests/modules/collide` pins that.

What one specifier names is a `Dep`: a `File` by id, a `Builtin` the runtime
implements, a `Wasm` module by its index in `Graph::wasm`
([wasm.md](wasm.md)), or a `Napi` addon together with the declaration file its
surface is read from ([napi.md](napi.md)). A file is a `Unit`, and the flags on
it are the rest of this document. `declaration` marks a `.d.ts` and
`global_script` one with no `import` or `export` at its top level; `json` marks
a constant and `types` names the declaration a `.js` is typed by. `deps` is in
the order the specifiers are written, and `value_deps`, `body_deps` and
`worker_specs` decide what runs before what.

The thing this arrangement makes possible that node cannot have is that
**resolution can fail the build**. Node discovers a missing module when control
reaches the import, which for a lazily imported module can be in production;
here every specifier is resolved before any code is emitted, and the same
property is what would make folding a computed `import()` sound at all.

## Resolution

### Relative specifiers and the extension rule

`./m`, `./m.ts` and `./m.js` all find `m.ts`. The last of the three is the rule
`moduleResolution: nodenext` has and every published package is written
against: a `.js` specifier means the `.ts` it was compiled from. The resolver's
alias table therefore tries `.ts`, `.tsx`, `.js` and then `.d.ts` for a `.js`
specifier, with `.mjs` and `.cjs` handled the same way through `.mts` and
`.cts`, and its extension list is the eight source spellings followed by the
three declaration spellings. The declaration spellings come last so that a file
with code in it wins over one that only describes code, and they are there at
all so that `import type { P } from "./p"` where only `p.d.ts` exists still
resolves.

Inside that list, the order was a measured problem. The hand-written resolver
this replaced appended each of the eight source extensions *before* it tried
the path the specifier wrote, so `./m.ts` asked for `./m.ts.ts`, `./m.ts.tsx`
and six more before asking for `./m.ts`. On a 257-file graph of 755 specifiers,
measured on this machine, the explicit-extension style cost 6,795 probes, 9.0
per specifier and 4.6 ms of resolution, where `./m.js` and bare `./m` were
already at one probe each and 1.3 ms. Trying the literal path after the `.js`
rewrites and before the appended extensions took all three styles to one probe;
on the 1,025-file graph resolution went from 15.7 ms to 4.7 and the whole load
from 24.2 ms to 13.4, with candidate paths from 27,522 to 3,058. Removing the rewrites from in front of the literal breaks every package on
npm, so they stay there. That probe counter belonged to the hand-written resolver and is
no longer printed; the phase split that remains is under `FERRITS_PHASES` below.

### Packages

The compiler and API ledger share Oxc's resolver. The pinned 11.24.3
dependency carries a local patch in `crates/ferrits/vendor/oxc-resolver`:
recursive target resolution distinguishes explicit null from an unmatched
condition. Null blocks later conditions; an unmatched condition permits them.
Array fallbacks preserve that distinction and the last invalid-target error.
`crates/ferrits/tests/resolver_targets.rs` compares imports and exports with
Node, including nested conditions, arrays and subpath patterns.

Bare specifiers walk `node_modules` upward from the importing file, as node
does, and then the tree this binary unpacked, where `lib/` is laid out the way
`node_modules` is. That order is what lets a program that installed
`@ferrits/tui`, published or linked from a workspace, get that copy by the
ordinary rules while a program that installed nothing gets the embedded one.
An embedded package resolves other `@ferrits/` packages from the application's
entry point as well. Otherwise a shared class imported by the application and
by an embedded library would arrive from both the installed package and the
runtime cache, creating incompatible class identities. Relative imports stay
relative to the embedded source; ordinary installed packages keep their own
dependency resolution context.

An `exports` map is an *ordered* object and the package decides which of its
keys wins: node walks the object's own keys and takes the first whose condition
is active. This compiler activates five conditions, `ferrits`, `source`, `import`, `node`
and `default`, and the list is deliberately short because naming more of them
means claiming to be more things rather than preferring them more strongly.
`module` is not among them, and outside an `exports` map the entry fields are
`source`, `module` and `main`, with `esnext` and `jsnext:main` left out: no
package in a 127-package sample sets either, and one still carrying a 2016
field is evidence its ESM build is stale rather than that it has one.
Preferring a stale build compiles different code quietly, where the CommonJS
beside it is refused by name for a `require` this compiler cannot resolve, and
a refusal is the better of the two. Subpath patterns, `"./*": "./dist/*.js"`,
and the `imports` map resolve, and `@types/<pkg>` mangling and `typesVersions`
are read on the declaration side.

Two of those conditions are this project's. `ferrits` is first so a package may
keep an entry written for this compiler beside the one it publishes for node.
`source` is Parcel's spelling, as a condition and as a top-level field, for a
package that ships the TypeScript it was built from. It is worth more here than
to a bundler. `tsc` erases annotations into the `.js` and re-declares only the
exports into the `.d.ts`, so a published build has types for about a quarter of
its functions and none for its internals, where the source has them for
everything. Measured before building it, across 132 packages the condition
names that appear in `exports` were `default` 46, `types` 36, `require` 19,
`import` 17, `node` 5, `browser` 4, `module` 3, `react-native` 2 and `bun` 1.
`source` appeared nowhere and no package carried the field, so it buys nothing
from the registry as it stands and costs nothing either: a package without the
key resolves exactly as before. `clap-ts@0.4.0` is the first package that opts
in, with `src` in `files`, a `source` condition ahead of the others in each
`exports` entry and a top-level `source` field, and node, bun and `tsc` still
take `import` and `types` from the same map.

The condition order was the most serious thing the hand-written resolver got
wrong, and it was silent. It walked a fixed list of seven names and took the
first the object happened to have, so for `{ "node": "./node.js", "import":
"./import.js" }` it compiled `import.js` where node runs `node.js`. Nothing was
refused and nothing was reported; a different file was compiled in. The order
is a property of each package rather than of this compiler, so no list is right
for two packages that disagree, and that is why the fix was a resolver that
walks the object rather than a reordered list.

### `oxc_resolver`, and why it was adopted

Resolution goes through `oxc_resolver`, pinned at `=11.24.3` in `Cargo.toml`.
It depends on no `oxc_*` crate at all, so the `=0.147.0` pin across the parser
crates has nothing to agree or disagree with; the name invites the assumption
and it is wrong. What it costs is dependencies: at adoption it added 33 crates,
among them `dashmap`, `rustix`, `simd-json`, `serde_json` and `indexmap`, and a
clean release build of it measured 3.3 seconds of wall clock on 32 cores and
about 21 CPU-seconds. That is a positioning cost rather than a technical one.
This compiler forbids `unsafe_code`, and several of those crates contain
`unsafe`; `forbid` is per crate and does not reach a dependency, so nothing
breaks, but the claim gets quieter.

Speed is not the reason, and the numbers say so. On the 257-file graph, both
resolvers answering identically on all 755 specifiers, measured on this
machine in milliseconds:

```
                                     ./m.ts   ./m.js    ./m
hand-written, after the reordering     0.90     1.03    0.83
oxc_resolver, one resolver, cold       0.37     0.47    0.57
oxc_resolver, a resolver per call      8.65     8.95    9.09
oxc_resolver, cache already warm       0.13     0.18    0.16
```

Row two is what a compile has: one resolver, every specifier met once,
cache starting empty. It is 1.5 to 2.4 times faster, which on this graph is
half a millisecond of a 24.7 ms compile. Row four measures resolving the
same specifier twice, which a compile never does, and is there only because a
naive benchmark produces it. Row three is why `resolver()` is built once
per load: constructed per call it is ten times slower than doing it by hand.

What it buys is `resolve_dts`, a second entry point implementing
`ts.resolveModuleName` under `moduleResolution: "bundler"`: a two-pass
`node_modules` walk taking TypeScript and `@types` across all ancestors before
JavaScript, `@types` name mangling, extension substitution, `typesVersions`,
and ignoring `types`, `typings` and `main` when `exports` exists. Against the
three programs the hand-written resolver refused, `./m.js` beside `m.d.ts`, a
package with `main` and `types`, and a `paths` alias, `resolve` answered the
implementation and `resolve_dts` the declaration in every case. It also brings
`tsconfig.json` with `extends`, `baseUrl`, `paths` and project `references`
resolved transitively, and `exports` and `imports` maps with condition
ordering. None of those is a feature anybody here wants to own: the three
cases are what got measured, not what exists, and the 200 lines they replaced
already got all three wrong.

Two things were rejected on the way. Replacing the resolver *for speed* lost on
the numbers above and would have been the wrong reason to do the right thing.
Keeping the hand-written resolver and adding the declaration pairing by hand
was not much code for the three measured cases, and that was the trap:
`typesVersions`, the two-pass `@types` walk, condition ordering and `extends`
chains are each small and there are dozens of them.

### `tsconfig.json`

Only what is TypeScript's is read from the file. Resolution
discovers it from the importing file, which is why `Loader::dep` hands the
resolver the file rather than its directory: `baseUrl`, `paths`, `extends` and
`references` come from that, so `import { answer } from "@lib/util"` under
`paths: { "@lib/*": ["src/lib/*"] }` resolves.

`compilerOptions.types` and `typeRoots` are read by `tsconfig_types`, which
walks up from the entry to the first `tsconfig.json`, follows `extends` for at
most eight steps so a config that extends itself stops, and loads each named
package's declaration entry before the entry file so that what a global script
declares is in scope for every file. Only the explicit list: TypeScript's
default is every package under `typeRoots`, which for a real `node_modules` is
hundreds of declaration files on every compile and a flood of refusals for
surfaces nothing asked about, and a name left unknown by the narrowing is a
refusal rather than a wrong answer. The file is parsed as a JavaScript object
literal, the same way a `.json` import is, which is what tolerates the comments
and trailing commas a `tsconfig.json` is allowed to have.
`tests/modules/tsconfig_types` uses both a `node_modules/@types` root and a
project-local `typings` one.

`strict`, `target` and `noUncheckedIndexedAccess` are not read. The
compiler's default is strict with `noUncheckedIndexedAccess`, and
`--unchecked-index` is the flag that turns the latter off; letting a resolver
setting change what a program type-checks as would be a second source for a
decision that has one. What this compiler is told about a program that the
source cannot say is `ferrits.toml`, a file of this project's own
([cli.md](cli.md)), and `tsconfig.json` stays TypeScript's.

### Builtins, and this project's own names

`node:fs` and `fs` name the same module, because node resolves both and a
program written for node writes either. `MODULES` in
`crates/ferrits/src/api/mod.rs` is the list of importable surfaces, and
`normalise_specifier` answers a specifier against it. Three names are
prefix-only, `PREFIX_ONLY` being `ffi`, `sqlite` and `test`: node answers
`MODULE_NOT_FOUND` for the bare spelling, so `import { test } from "test"` falls
through to the resolver here as it does there and a `./sqlite.ts` beside the
file still wins. `MODULE_ALIASES` maps `assert/strict`, `path/posix` and
`util/types` to the dotted surfaces the table already holds, so one surface is
one list; `node:path/win32` is deliberately not aliased, because answering
POSIX separators to a program that asked for Windows ones is a divergence
rather than a gap. `NODE_BUILTINS` in the loader is every name node answers to
bare, so that `import vm from "node:vm"` says the module is not one this
compiler implements rather than that a package could not be found. The other
direction is `promises`: `fs.promises` and `import { promises } from "fs"` are
the module `fs/promises`, which `api::nested_surface` answers for the four
modules node hangs one on, so the member and the specifier are one surface.

The types `@types/node` declares rather than any module exporting them are
answered by name. `NodeJS.Timeout`, `ProcessEnv`, `Dict` and
`ErrnoException` resolve to the types this compiler already has for what they
name, in `infer/decl.rs::nodejs_type`, and a name there is not refused as a
missing namespace but as a type not built. The records a module's calls answer
are importable under node's names, `AddressInfo` from `net` and its
neighbours in `MODULE_TYPES`, and read as the record the call builds.

A `ferrits:` name requires its prefix, and the asymmetry with `node:` is
deliberate: nothing obliges this compiler to answer the bare `tui`, and doing
so would shadow whatever a program had at `./tui.ts` or in `node_modules`.
`ferrits:tui/widgets` is `@ferrits/tui/widgets`, handed to the resolver like any
bare name, with the embedded `lib/` as one more `modules` directory after the
project's own `node_modules`; a name no package answers falls through to the
table, which is what `ferrits:parallel` and `ferrits:raylib/raw/*` are, and a name
neither answers is refused with the list of what exists. `lib/node/` and
`lib/global/` are not packages: `NODE_SOURCES` says which node modules are a
file rather than a table, and it is asked before the table because
`timers/promises` is in both and the table has no members for it.

Between the two is an overlay, node's own shape of `lib/fs.js` over
`internalBinding("fs")`: `NODE_OVERLAYS` names the node modules that are a
table and a file over it, `fs`, `fs/promises` and `child_process`, and the file
answers the names it declares while the table answers every other. The module
stays the table's to every pass, so its special cases and lowering rules still
hold for `execSync`; `lib/node/child_process.ts` declares `spawn`, `exec` and
`ChildProcess`, and its `export * from "ferrits:internal/child_process"` is the
fall-through. `ferrits:internal/<m>` is the table under its binding's name,
reachable from `lib/` and from nothing else (`INTERNAL_NS`), and a few are
bindings with no public module at all: `fd`, `process_wrap`, `pipe_wrap` and
`uv`, as node's `internalBinding` has names no program imports. The check stage
types a binding by the `@types/node` declarations of the module it is under,
`ferrits:internal/fs` as `node:fs`, unless that module is wholly a file: the
declarations of `node:zlib` are then the file's own, so `ferrits:internal/zlib`
is typed by the table alone, which is what it is.
`GLOBAL_SOURCES` maps `Temporal` and the WebGPU names to their files, and a
file whose unresolved references name one of those globals, or one of the
members in `GLOBAL_LIBRARY_MEMBERS` that a library defines on a surface the
table laid out, gets the module as a dependency it did not write. A member's
definition site, `X.prototype.m`, is never a reach for it, or the library
would be its own dependency. What the name then means is what the file
exports: a global whose file exports a binding of the global's own name *is*
that binding, which is `navigator` and `GPUBufferUsage`, and one that does not
is a namespace over the file's exports, which is `Temporal`.

### A branch the target cannot reach

[`Ferrits.build` and `ferrits:build`](conditional-compilation.md) expose the
requested output target and declared application features. Their conditions
use the same evaluator as compatibility guards, with semantic binding
identities so local variables cannot be mistaken for compiler constants.

Cross-runtime libraries ship one implementation per runtime and pick between
them at startup. Every check it picks with is a constant here, because the
target is known when the program is compiled, so the arms that cannot run are
not merely dead code: their specifiers are never collected, and the files
behind them are never read, parsed or compiled. `compilation::Eval` folds
`typeof X`, including through `globalThis.X`; `"X" in globalThis`;
`globalThis.X` for its truthiness; `process.versions.node` with or without the
optional chain; `process.platform` and `process.arch` against a literal; and
`&&`, `||`, `!`, a ternary and an `if`/`else if` chain over any of those.
`"trimStart" in String.prototype` folds too, because that is how a polyfill
bundle asks and folding the guard is what stops a refusal firing for a member
that is already here.

`api::global_typeof` is the table behind the `typeof` answers and its values
are node 26's own, read from node rather than assumed. Two sets are
deliberately absent: `navigator` and `fetch`, which node has and this does not
fully, so an answer either way is a claim this compiler cannot keep; and
`module`, `require`, `__dirname` and `__filename`, whose answer turns on whether
the file is a module rather than on the runtime. `unjs/std-env` is the library
that names the forms, and reading it was worth more than surveying for them:
its checks are `"Bun" in globalThis` rather than `typeof Bun`, and its `isNode`
is `!!process?.versions?.node`. Measured across 2,981 files of real packages,
the checks that appear are `typeof globalThis` 64 times, `self` 52, `window`
49, `process` 47, `document` 47, `global` 37, `process.versions` 29 and
`process.platform` 21; the browser globals dominate, and they are the ones that
have to fold to `undefined` for the node branch to be reached at all.

The loader, the checker and the builder all ask the same `fold_bool`. Eliding
in the loader alone left the checker typing an import whose module had never
been loaded, and fixing that left the builder doing the same; an arm that is
dead for one of the three and alive for another is a miscompile rather than an
error. `tests/modules/runtime` is four implementations, one importing
`bun:sqlite`, and two files loaded out of five.

## A name may be exported by the file that imported it

`import { X } from "./y.ts"` and then `export { X }` is what a barrel does,
and the export names a binding this file has rather than one it declares. Read
as a declaration alone it was a name the file did not declare, which
`References.ts` says forty lines at a time.

`Analysis::alias` points a local binding at the one it was imported from, and
one hop is not enough: a program importing from a file that re-exported what
*it* imported lands on the middle binding, which is nobody's global and which
the MIR builder has nothing to load. `aliased` follows the chain to its end,
bounded, and both halves read it.

## A namespace of types is one of the names a file exports

`export declare namespace Repeat { interface Options {} }` registers its
member flat, as `Repeat.Options`, which is how a namespace holding a namespace
is flattened whole. What the export list knew nothing about was the namespace
itself, so `import type { Repeat }` beside it read "not exported by" and every
use of a member under it followed. Effect writes the pair beside the `const`
it describes, twenty times over.

The export carries the declaring file and the prefix, and an importer
resolving `Repeat.Options` puts the two together. A namespace *import* needs no
prefix, that spelling reaching the file directly, which is why this is a pair
rather than a file.

Inside the namespace a bare name is that namespace's member first, which is
ordinary lexical scope and which the flattening cannot say on its own. The
rewrite that answered one held only the names exactly one namespace declares,
so `namespace DateTime` and `namespace TimeZone` each declaring a `Proto` put
nothing there and `interface Offset extends Proto` was refused. The scope
travels with the declaration being resolved instead, taken from the flat name
it is filed under, which is what an alias body resolved lazily needs as much as
an `extends` does.

## What a declaration file contributes

### A declaration alone

A `.d.ts` is signatures with no code behind them, and `Unit::declaration` marks
it. Importing a type from one is what it is for. Importing a *value* from one
is a compile error naming it, `twice is declared in m.d.ts but its
implementation is not compiled`, because a declaration asserts that something
exists and does not carry the code, and laying out memory according to an
assertion is how this segfaults on someone else's package. The one exception is
an addon's declaration file, where the code exists and is the addon's and what
crosses is converted by Node-API's ABI rather than read at this compiler's
offsets ([napi.md](napi.md)).

**Who is doing the importing decides where that boundary is.** A class is a
type as well as a value, so the rule fired on `import type { Stream }`, which
is erased and carries nothing across, and on a `.d.ts` naming another `.d.ts`'s
class, which `code_files` skips for having no code in it. `undici-types` writes
`node:stream`'s `Duplex` in a hundred and six signatures and reached none of
them. Neither can call anything, so the boundary is checked one file later,
where something with code in it imports the name and can do something with it.

The same question settles three other refusals a declaration file used to
draw. A class it declares is a type there and never a layout, an ambient
specifier answering no value import at all, so a base this compiler holds in
its table rather than as a class costs nothing until something builds one. A
member it declares with no body is describing a surface rather than extending
it, the pair rule still matching across files for the `@types/acme` and `acme`
split that needs it. And a global it declares with no write is describing the
host: `@types/node` says node has an `AbortController`, and nothing in it was
ever going to assign one. All three are refused where a file with code in it
writes them, which is what `merge_split_decl.ts` and `merge_global_bare_write.ts`
pin.

### `declare module "x"` in more than one file

TypeScript merges them and so does this. The specifier names a *view*, which
owns the exports and is what an import resolves to, and each declaration is a
*part*, registered as an ordinary unit with its own lexical scope and its own
source spans. `ambient_parent` and `ambient_parts` carry the relation and a
part arrives as a file dependency of the view, so dependency-first order fills
the view before anything reads through it and a part discovered later joins the
view the first one reached rather than starting a second.

`export_home` is the whole of the difference at the checker: a part records
what it exports into its `ambient_parent`, which is the file itself for
everything that is not one. A name a part declares and does not export stays
private to it, and an export's `type_origin` still names the part, so the
merge is over the exports and not over the scopes.

By TypeScript's own rule, a declaration file with no top-level `import` or
`export` is a *global script*: what it declares is what a program writes without
importing it, and `declare_types` files its names as it reads it. Every `@types`
package reached by `/// <reference />` is one of these.

### A `.js` and its `.d.ts` are a pair

Any TypeScript compiler needs two answers for one specifier, the file that runs
and the file that describes it, and a resolver that returns one path has to
pick between them. Given one path, the hand-written resolver picked the declaration and dropped
the implementation standing next to it, so `./m.js` beside `m.d.ts` and a package
shipping `main` with `types` were both refused, with a diagnostic that was
accurate about what happened and useless about what was wrong. Node runs both.

Resolution now answers twice. `Loader::dep` asks `resolve` for the code half,
and for a file with no annotations of its own, which is every JavaScript
spelling, `pair_types` asks `resolve_dts` for the declaration and records it on
`Unit::types`. `.ts` types itself and is asked nothing, which is nearly every
import in every program here. The two questions go to two resolvers over one
shared cache, `resolver()` and `dts_resolver()`, because they want opposite
answers from the same `exports` object. `{ "types": "./dist/types/index.d.ts",
"import": "./dist/index.js" }` has to answer the `.js` to the first and the
`.d.ts` to the second, and one list that prefers `types` is what made a
declaration arrive where the implementation belonged. `deps_of` then adds the
declaration as an edge of the file it types, so a signature is resolved in the
declaration's scope: `parser.d.ts` writes `CommandDef` and means the interface
`types.d.ts` exports, reached through a specifier naming `./types.js`, and
without the edge the declaration is ordered by its code dependencies alone and
every such name reads as unknown. `collect_fns` takes a JavaScript function's
types from its declaration while the implementation supplies the arity and the
code, and `class_typed_by` does the same for a class, whose compiled form
writes `this.count = start` in its constructor and declares nothing.
`tests/modules/typed_js`, `extension` and `polyfill` are the fixtures.

A declaration beside a `.js` is an assertion rather than a proof, and every
value crossing that boundary is trusted for calling and unproven for layout.
That is the rule the pairing sharpened rather than replaced: what stays refused
is the case the message was written for, a declaration with no implementation
anywhere.

**Most of npm keeps its declarations in a tree of their own**, which is what
`tsc --declarationDir` produces: `dist/index.js` beside `dist/types/index.d.ts`
rather than beside `dist/index.d.ts`. The `exports` map spells both halves out
for the entry, and nothing inside the package is named by a specifier the map
can answer: `dist/index.js` reaches `./inner.js` relatively, TypeScript's
algorithm looks for `dist/inner.d.ts`, and a parallel tree does not have it. Of
the thirteen files behind Hono's published surface, nine are internals it does
not export at all. `record_dts_root` remembers the pair the entry resolved to,
only where the two stems match and the directories differ, which is what makes
it a rewrite rather than a guess. `parallel_dts` then finds the declaration for
any file under the code root at the same path under the declaration root.
`code_for_dts` is the mirror: inside `dist/types` every relative specifier
lands on another declaration, and a value read across one of those edges had no
code behind it. Both fail closed: no file at the rewritten path is
the answer they had before. `tests/modules/parallel_dts` is the fixture.

### `@types/node` describes a surface this compiler is

`crates/ferrits/src/api/` is one table holding every node module, global and
member, and `dep` answers a `node:` specifier from it before it looks at any
declaration at all. `@types/node` describes the same surface to `tsc`, so
reading it adds a second description that can only disagree with the first.
Checking its 85 `/// <reference />` files is where every refusal about
`undici-types`, `Buffer`'s alias spellings, node's web globals and
`class Stream extends EventEmitter` came from: declarations of members held
under another name or not built, in files no program imports from. `types` in a
`tsconfig.json` and `/// <reference types="node" />` both skip it now, which is
`own_types_package`, and Effect's corpus went from 414 refusals to 107 with no
name left unresolved. `tests/modules/tsconfig_types/tsconfig.json` avoided
naming `node` for this reason before there was a rule.

A program wanting a type only the package has names it and is told the name is
unknown, which is this compiler's answer everywhere else.

### A type package's entry is what its manifest says

`declaration_entry` reads `types` from the manifest, and `types_package` is the
walk up `node_modules/@types` that finds it. Both halves of the question use
it: the `types` list in a `tsconfig.json` and a `/// <reference types="x" />`
in someone's declaration file, so a package named both ways is one file and one
`FileId`.

Asking the declaration resolver instead reads `typesVersions`, and it takes the
first range in the map rather than the one this TypeScript matches.
`@types/node` publishes `<=5.6` and `<=5.7` and neither is current, so
`undici-types`' reference to it answered `ts5.6/index.d.ts` while
`tsconfig.json`'s `types` answered `index.d.ts`, and the package arrived twice
under two entries with `Buffer.of`, `copyBytesFrom` and `allocUnsafeSlow` each
declared in both. `tests/modules/at_types` ships a range of its own where a
corner is a number, so picking it fails rather than answering a second shape.

### A type-only import wants the declaration and nothing else

`import type { Request } from "express"` wants `@types/express`. Resolving it
the way a value import is resolved found `express/index.js` and compiled the
package, and what the program got was every unresolvable `require` in
somebody's JavaScript. So a specifier a file only ever reaches for a type,
which `value_deps` decides, is asked of `resolve_dts` first and taken when the
answer is a declaration file; a local `import type { T } from "./t"` answers
`./t.ts`, which is not one, and falls through to the resolution it always had.

Every import inside a declaration file is one of these, whatever it is written
as. A `.d.ts` has no runtime, so `import * as core from
"express-serve-static-core"` in one cannot reach a value however much it looks
like it does, and reading it as a value import pulled `body-parser`'s
JavaScript, and `debug`'s under it, into a program that asked for two types.
That specifier is also not a node resolution at all: it means
`node_modules/@types/express-serve-static-core`, which node's algorithm answers
nothing for. TypeScript's does, so it is asked, only from a `.d.ts` and only
after the ordinary resolution has failed. `tests/modules/at_types` pins both
rules.

`/// <reference path="..." />` and `/// <reference types="..." />` are followed.
They are TypeScript's own way of saying one declaration needs another and the
only edge a `.d.ts` has that is not an import. `@types/node`'s `index.d.ts` is
85 of them and no imports at all, so before `references` read them a package of
52 files loaded as one and every name in it read as missing. That was silent,
which is the failure this compiler is built not to have. `path` names a file beside this
one and `types` a package, which the declaration resolver answers through
`@types`; `lib` names a TypeScript standard library and is skipped, because that
surface is `crates/ferrits/src/api/` here and pulling in `lib.esnext.d.ts` would
describe a second one.

### What the pair reaches, and what caps it

Pairing buys *calling into* a JavaScript package, and it does not by itself
buy *compiling* one, because compiling one means compiling its internals and a
`.d.ts` describes only the public surface. The published `clap-ts@0.3.0` is the honest test: `main: dist/index.js`,
`types: dist/index.d.ts` and an `exports` map with a `types` condition per
subpath, which is the shape 24 of webpack's 43 dependencies have. Thirteen
files load and every `.js` finds its `.d.ts`. What is left is diagnostics that
all say one thing, `readEnv(name)`, `makeSpec(key, def, argsOverrideSelf)`,
`constructor(message)`: a parameter needing a type annotation on a helper
nothing exports and nothing declares.

The whole-program answer is the dual of `infer_returns`: **an unannotated
parameter is inferred from its call sites**, in `infer_params` in
`crates/ferrits/src/infer/check.rs`, because every call site is in hand by
construction, which is the assumption an ordinary TypeScript checker cannot
make. Types travel forward from the declaration, which pins the exported
signatures, rather than out of a constraint system. Each round settles the
helpers reached from whatever settled last, a call written inside a function
whose own parameters are still unknown says nothing until the round that
settles that function, every call site has to agree, a literal is widened to
its base type, and the rounds are bounded at `PARAM_DEPTH`, sixteen. Anything
the walk cannot settle keeps the diagnostic it had, which is what makes the
whole thing additive: a parameter with no annotation is an error before any of
it runs. Across the four `.js` files of `clap-ts@0.3.0`, 196 parameters have
nothing to say for them and 190 of those get a type.

Three more mechanisms sit beside it. Generic functions are declared next door
too: `tsc` erases `<T>` with everything else, so `defineCommand<const T extends
ArgsDef>` arrives as `function defineCommand(def)` and the declaration's `T`
resolved against nothing; `GenericFn` carries the body apart from the
signature, the signature staying the declaration's, and `collect_fns` looks
next door for the type parameters the `.js` cannot have. An empty container
takes its type from what is put into it. 53 of them are in that one `dist`, 35
`= []`, 10 `new Map()`, 4 `new Set()` and 4 `new WeakMap()`, each of which
this compiler refuses by name. `filled_with` in
`crates/ferrits/src/infer/fill.rs` reads `lines.push(s)` instead, over the file's
nodes so a write inside a lambda counts and by symbol so a `lines` in one
function says nothing about a `lines` in another. And a value is followed into
the calls it is handed to: the parser threads one `state` through every helper,
so `state.warnings.push(msg)` is written where `state` is a parameter and a
different symbol, and `carried_to` follows it one call at a time, which is
exact rather than an alias analysis because the call says which parameter the
value became. A value that reaches a field, a container or a closure on the way
is not followed. `tests/modules/inferred_js` and `filled_js` pin these.

What caps it is not missing information. `clap-ts@0.3.0` stops at eight
diagnostics over six helpers, and every one is the same thing: **nothing here
revises**. A parameter settles once and is frozen, and an unannotated return is
read once. That is what makes the loop terminate and the mechanism additive,
and it is also the ceiling: `resolveHelpTarget`'s parameters settle in one
round, so its body is walked in the next, so `return { command, parentNames }`
was read a round before those names had types, and the shape of numbers it
answered is the one it keeps. Two ways out were tried and both are recorded
because they look obviously right. Holding `infer_returns` until the body has
been walked once took eight diagnostics to twenty, because every caller reads
`void` for a round and the cascade stalls before it starts. Letting an
unsettled container answer `never` rather than the `number[]` its refusal falls
back to also gave twenty: fewer wrong answers means fewer answers, and a
function settles only when every parameter has one. Getting the last six wants
a fixpoint that may revise an answer when something it rested on improves,
which is a different thing to build and a different thing to argue terminates.

### The source a package can ship instead

That ceiling is `tsc`'s doing rather than any package's, so the way past it is
for a package to publish what it was built from, which is the `source`
condition above. On the package as installed from npm:

```
clap-ts@0.3.0    13 files    20 diagnostics   14 of them an internal helper
clap-ts@0.4.0     7 files     0 diagnostics   compiles, and the binary runs
```

`hello world`, byte-identical to node and bun: a program depending on a
registry package, compiled to a native binary. JSR publishes TypeScript as the
artifact, and through its npm compatibility registry a package arrives with
both halves side by side: `@jsr/std__encoding@1.0.11` is 35 `.ts`, 20 `.js` and
18 `.d.ts`, with `base32.ts` beside `base32.js` under the same stem. Nothing
had to be built for it, because the `exports` map names `./base32.js` and the
`.js` to `.ts` alias already applies to an `exports` target, so the source is
what loads. Anyone designing a heuristic that maps a `dist` path back to a
`src` one should know that for JSR there is nothing to map and for everyone
else the `source` condition says it without guessing.

## `.json` is a constant

A `.json` import is read when the program is compiled and becomes the one
constant it is. `add_json` wraps the file's text as `const json = <text>;
export default json;`, one line of prefix and no newline so every line but the
first keeps its number, and parses that as a module. Layout is an object literal's, by the same machinery, so `conf.port` is a load
at a known offset and there is no parser in the binary. That is strictly more than
node has, which parses the file at load and hands back `any`: here the field
names and their types are known and `conf.prot` is a compile error, `object has
no property prot`. Both `import conf from "./conf.json" with { type: "json" }`,
which node requires, and the bare form, which TypeScript's `resolveJsonModule`
writes, are accepted. It is the same move `name_default_exports` makes one
level down for `export default { s: padStart }`, which is rewritten to a named
binding before `SemanticBuilder` runs so that every pass downstream sees an
ordinary default export.

Node exposes a JSON module's value as its default export and nothing else, so a
named import of one is refused with the rule rather than with a missing name:
`conf.json is JSON, whose only export is the default one`. Two shapes are
refused because the two syntaxes read the same text differently or not at all.
`{"__proto__": x}` is an own property to `JSON.parse` and the prototype to an
object literal, so a `__proto__` key is refused by name. An array of mixed
types has no single element type, so `[1, "two", true]` is an error naming the
two types at each index rather than a widening to something dynamic.
`tests/modules/json` is the fixture, and `zig`'s `.zon` is the prior art: a
data file imported becomes the literal value at compile time, with the result
type propagated into it.

webpack's dependency tree, 43 packages and 425,540 lines, measured the format
gap this closed: of 75 diagnostics, 46 were `.json` imports, 77
`.json` specifiers appear across those packages and 18 of them are
`package.json`, usually to read a version string. A format that resolves and is
not source is now refused by its extension, `./x.txt is a .txt file, which this
compiler does not import yet`, rather than by a message about resolution that
sent the reader to look for a missing file that was right there. Raw text
imports have no standard behind them and no caller here.

## Evaluation order and cycles

Module bodies run dependency-first, depth first, in the order the specifiers
are written, which is the order a JavaScript engine uses and is observable
through a side effect at the top level of a module. `Graph::order` is that
walk over every edge, which is the order declarations are collected in,
`tests/modules/reexport` pins it, and the sort itself is 0.2 ms over 1,025
files and 3,058 edges. What a thread runs is `Graph::evaluation_order`, the
same walk from the file its first statement is in over the edges a module is
evaluated for. An edge the source reaches only for a type is not one: `import
type` is erased before the program runs, so the file behind it has no top
level on that account, where it used to be run and to go ahead of the files
imported for a value. A worker's edge is not one either, being another
thread's first statement, and a worker's own order is the walk from its file
([threads.md](threads.md)). The edges that walk steps over are found the way
`order` finds its own, below, but over the edges a module is evaluated for:
a ring that closes only through an `import type` is no ring once the program
runs, and a file behind a cut edge runs straight after the file importing
it, never after the entry (`tests/modules/deferred_edge_before_importer`).

Node allows a cycle, with a partially initialised namespace: a module in one
sees its importer's bindings as uninitialised until they are assigned, and a
top-level read of one throws a `ReferenceError`. Real code relies on this
working when the reads happen inside functions called later, and published
packages have them. `@fastify/ajv-compiler`'s `index.js` and `standalone.js`
each `require` the other at the top of a body. `ajv/dist/types` and
`ajv/dist/compile` each name the other. Hono's `context.ts`, `request.ts` and
`types.ts` close a ring through `import type`, and `lib/global/temporal/`'s
`plain.ts` and `zoned.ts` name each other for a value that each reads only
inside a method. The whole-program answer is better than node's, because every
binding and every read is in hand.

An import is an ordering constraint only where the importing file *reads* it
as its body runs. `Specs` records every name read with no function between it
and the module body and outside any type annotation, traces each back to the
import that bound it, and the result is `Unit::body_deps`. A bare `import
"./x"` and a re-export are in it unconditionally, because the side effect is
the whole point of the one and the forwarded binding is read wherever it lands
for the other. `value_deps` is the wider set, every specifier reached for a
value at all, and an `import type` is in neither. `runs_before` then says which
edges a body has to wait for, and four kinds are not. A declaration file has no
statements. The edge from a `.js` to the declaration that types it is not an
import; `deps_of` adds it so a signature resolves in the right scope. The
pairing of a *dependency's* declaration has no specifier of its own. And an
import whose names are read only inside a function or only in a type position
is read after every module body has run. `export { name }` of a binding the
file already has is in neither place: it is a live binding to the name, read
by whoever imports it, and counting it as a read made tsc-ts's checker a
cycle, `checker-symbols.ts` re-exporting the `getTypeOfSymbol` it imports from
the module that imports it back (`tests/modules/reexport_cycle`). Those edges
still order the collection of types,
which is why `deps_of` keeps them. What they are not is a reason to refuse a
program.

`order` walks the graph, and when a cycle closes it looks along the ring for
an edge nothing waits for. Finding one, it cuts *that* edge and walks again,
rather than the edge the walk happened to close on, because cutting the latter
would order the two files by which was reached first. `Graph::cycle` records
that a cut happened, and `infer` then runs its declaration passes once quietly
first, because a cycle has no order that puts every file after the ones it
takes a function's signature from. A ring on which every edge is read as the
body runs is the error it always was, `import cycle: a.ts -> b.ts -> a.ts`,
naming the files; a `const` in one initialised from the other is exactly that,
and saying so at compile time is a better answer than node's run-time
`ReferenceError`, not a worse one. `tests/modules/typecycle` is the fixture,
and the loader's own rule for two `lib/` files is the same rule: a class named
only inside a method is not an ordering constraint, a `const` initialised from
the other file is.

## `require`, `import()` and `import.meta`

`require("./m")` and `await import("./m")` are binding forms rather than loads.
Whatever module they name is already linked into the program, so there is
nothing to load and nothing to return, and what is left is the name on the other side of
the `=`; `loader::module_specifier` is the one reader for both. `import * as m`
resolves at compile time the same way, so `m.parse(s)` is the direct call
`parse(s)` is. A program that declares its own `require` means that one, which
the scoping table decides, and `import("pkg").Name` in a type position is a
type-only edge: it is still a dependency, because the name is resolved in that
file, and it imposes no order on the bodies.

Only a literal argument is accepted. A computed one, `import(`./${name}.ts`)` or
`require("./" + n)`, is a compile error, `a computed import() cannot be
resolved ahead of time`, because a module only the running program can name has
nothing to compile. The design for folding a bounded set is under what is left.

One ordering divergence stands and is recorded here rather than hidden. A
literal `await import("./side.ts")` is an edge like a static import, so
`side.ts`'s body runs at startup in dependency order; node runs it at the first
`import()` that reaches it. For `console.log("main first"); await
import("./side.ts")` where `side.ts` logs at its top level, node prints `main
first` then `side body` and this prints them the other way round. A module with
no top-level side effect cannot tell the difference, which is why every
fixture passes, and the fix is the once-guard described under what is left.

`import.meta.url`, `.filename` and `.dirname` are constants, because every one
of them is known when the file is compiled; `Unit::meta` answers them. Any
other property is refused by name, `import.meta.env is not supported`.

The entry file is the exception, and it answers the executable as the program
runs: its real path, that path's directory and its `file:` URL. That is what
node's single executable applications answer for `__filename`, and it is what
makes `realpathSync(process.argv[1]) === import.meta.filename` hold of the
program that was run, `argv[1]` being the executable here. Nothing the loader
resolved changes with it: an import, an `import()` and a worker's
`new URL("./w.ts", import.meta.url)` were settled against the source while
compiling. What does change is a data file found beside the entry's source
at run time, which a binary has to be told the path of, as
`tests/modules/config` is with its `args` line.

## A worker's file is a second entry point

`new Worker("./w.ts")` names a file the way an import does, and the file is
compiled into this binary as an entry point of its own rather than loaded at
run time, so the argument must be a literal in one of node's two spellings. The
bare string is relative to the *working directory*, which is node's documented
rule, and since there is no working directory when the program runs the rule is
applied where the compiler stands. `new URL("./w.ts", import.meta.url)` is
relative to the file, which is node's other rule and the one its documentation
recommends, and is why `tests/modules/worker` matches node and bun from any
directory. A computed argument is refused where it is written. The specifier is
in `deps` and `value_deps`, because the code has to be loaded and its types
collected, and not in `body_deps`, because nothing in it runs before the file
that names it and a cycle through one is not a cycle. `worker_only` is the
complement of what start-up reaches over every edge that is not a worker's,
and a file in it has its top level left out of `main` and its bindings emitted
per thread ([threads.md](threads.md)).

## A dependency that is not installed

When a build cannot resolve a bare specifier it runs the project's own package
manager, once, and asks again. `install_once` is reached only where a bare
specifier has already failed to resolve, so a build with everything installed
pays nothing, and it installs nothing itself: resolution, fetching, the store,
the lockfile and the `node_modules` layout are a package manager's job, and a
compiler that grew its own would be a second one with a second lockfile. Which
manager is the project's comes from its lockfile, `bun.lock`, `bun.lockb`,
`pnpm-lock.yaml`, `yarn.lock` or `package-lock.json`, because that is the file
that says which one made `node_modules` and a tree installed by one and topped
up by another has two hoisting rules in it; with none, the first of `bun`,
`pnpm` and `npm` on `PATH`. Installation runs at the nearest directory with a
`package.json`, both resolvers' caches are cleared because they had cached the
tree as it was, and a second miss in the same build does not run it again.
This compiler had a package manager embedded, `aube`, and removing it took the
tree from 577 crates to 121 and the binary from 41.1 MB to 20.5; `ferrits
install` and `ferrits add` are refused by name and say that a build already
does it ([cli.md](cli.md)).

An optional dependency that is not installed is the one shape this does not
help, and it is not a webpack quirk:

```js
try {
  swcMinifier = require("@swc/html");
} catch (err) {
  return { /* not installed, degrade */ };
}
```

`@swc/html` is declared `{"optional": true}` in `peerDependenciesMeta`, node
never resolves it unless the branch runs, and the `catch` is there because it
usually is not installed. Here it is a hard compile error on a package node
runs without complaint, and on webpack's tree it is 31 of the diagnostics left,
nine packages each named twice because the code reads the package and then
its `package.json` for a version. The obvious answer, compiling the `require`
to a throw of `MODULE_NOT_FOUND` for the written `catch` to take, was costed at
twenty lines and both halves of the estimate were wrong. The builder has never
synthesised a throw: every `Term::Throw` in the MIR comes from a source
`throw`, so a throw with no AST behind it needs a runtime function, a `NORETURN`
row that is pointedly not `NOUNWIND`, a call site in the builder and a seed into
`mir::unwinding_bodies`, about 150 lines across six files. And it would buy
less than it looks: `tsc --strict` exits 0 on the guarded `require` of a
package that is not installed *because `require` is typed `any`*, and reports
`TS2307` on `import * as m from` the same specifier. This compiler has no
`any`, so `const x = require("optional")` has no type to give `x` even in
principle, and the pattern only reaches code that discards the value. The
version worth having is a different idea, resolving what the program can reach
rather than what it mentions, and it is under what is left.

## What a module graph costs

Nothing in this repository is a module graph: the largest multi-file program
under `examples/` is four files. That is a gap in the gates rather than in the
benchmarks, and it had already cost a fix to a closure in an imported module
that no gate could have caught. So the sample is generated. `benchmarks/modules/gen.py`
writes one graph twice, as `.ts` and as `.mjs`, with the same file count, the
same import edges and the same statements in each file, so what the table
compares is two loaders rather than two languages. Each module imports the one
before it plus two random earlier ones, which reaches every module from the
entry and gives the graph a real shape rather than a chain's.
`benchmarks/modules/run.sh` reproduces the tables, `RUNS=7` and the median,
against node 26.8.1, the version `mise.toml` pins. Every number below was
measured on this machine at a load average under three unless it says
otherwise. The sample also found a bug: a 513-file graph was the smallest that
collided two metadata numberings LLVM refused, 257 passed, and no program in
this repository was ever large enough to reach it.

`FERRITS_PHASES=1 ferrits check <entry>` splits the load. On the 1,025-file
graph, milliseconds, median of three:

```
read          1.0
parse         3.8
semantic      2.8
renumber      0.1
scan          0.8
resolve       4.7
order         0.2
            -----
load         13.4
```

Parsing is 28 percent, resolution 35, the semantic build 21, reading off disk
7 and the topological sort 1. Sorting is worth naming because it is the part a
reader expects to be the problem, and nothing about it is worth touching.
Loading is also not where a compile goes. On the same graph the whole build is
`load` 14.7 ms, `infer` 33, `mir` 19 over 4,097 bodies, `rc` 17 and `emit` 28
for 6.5 MB of IR, so loading is 12.5 percent of the front end. On clap-ts's
`todo` CLI, a real program of seven files and seventeen specifiers, it is 1.4 ms
of load against 8 ms of type checking and 32 ms of everything after, 3.4
percent of a compile, and resolution inside that is 0.1 ms. Halving what is
left of resolution would move a whole compile by two percent on the generated
graph and by nothing measurable on the real program, which is why no cache,
mmap or parallel read is proposed here and why `oxc_resolver` was taken for
what it knows.

That CLI is where the arrangement pays for itself. Median of fifteen runs of
`todo --help`, at a load average of 4.5 so the ratios matter more than the
digits:

```
ferrits, native      0.3 ms      565 KB binary
bun                12.5 ms
node, type-stripped 23.4 ms
/usr/bin/true       0.2 ms      the fork and exec floor
```

The output is byte-identical to bun's. Startup is at the floor because the
work in the table above happened once, when the program was compiled.

Against node, `RUNS=7`, median, milliseconds. `total` is the whole process,
which for us is a compile and for an engine is a load and a run; `graph` is
that minus the same engine on a one-file program printing the same answer,
which is what the graph itself cost, and ours comes from the compiler's own
clock and needs no subtraction:

```
 files  specs   ferrits  graph    node  graph  node.ts  graph     bun  graph
     1      0      0.6      -    10.6      -     22.2      -    13.3      -
    17     40      2.0    0.2    13.1    2.5     34.3   12.1    16.5    3.2
    65    181      6.1    0.8    19.3    8.7     51.8   29.6    19.9    6.6
   257    755     24.7    3.2    33.2   22.6     96.3   74.1    28.5   15.2
  1025   3058    121.3   13.0    72.1   61.5    230.9  208.7    54.0   40.7
```

On graph work alone this is 4.7 times faster than node at 1,025 files and 16
times faster than node reading the same graph as TypeScript, and the margin
holds at every size; a second run at a load average of 4.6 gave 13.2, 62.7 and
213.8 for the three graph figures at that size, so the table reproduces. The
bun column does not reproduce and should not be quoted: its floor moved from
13.3 ms to 19.0 between runs, and subtracting a floor that noisy from a total of
the same order gave a negative graph cost at 65 files. Bun is somewhere between
two and three times slower on graph work and this harness cannot say more.
`node.ts` is the honest comparison for a program written in TypeScript, and it
is where node is worst: stripping types off 1,025 files costs it 208.7 ms
against 13.0 here. The `total` column says something different and should be
read as such. Up to 257 files a whole compile beats node's whole run; at 1,025
it does not, 121.3 ms against 72.1, because at that point this is generating
6.5 MB of IR and node is generating nothing. What comes out the other side is a
binary that starts in under a millisecond, which is the trade this compiler
exists to make, but it is a trade.

Where the generated sample controls the shape, webpack is the graph nobody
here wrote. Installed fresh, 43 packages and 425,540 lines of JavaScript, `import
webpack from "webpack"` loads 1,300 files and 13.1 MB with declarations and
JSON included, and before those were loaded it was 1,076 files and 11,457 KB in
101.0 ms: read 3.6, parse 43.0, semantic 31.3, renumber 0.6, scan 11.5,
resolve 11.1, order 0.0, over 4,112 specifiers. The graph is not what stops
it. Eleven megabytes across a thousand files resolve and parse in a tenth of a
second, and the shape of the cost is the generated graph's at ten times the
bytes. What stops it is the things a whole-program compiler declines on
purpose, counted across those packages: 73 computed `require`, 14 computed
`import()`, 27 `eval` or `new Function`, 127 `delete` of a property, 4 `new
Proxy`. webpack is a module loader, so compiling it is asking a closed world to
host an open one, and it is the wrong target for that reason rather than for
any number here. Every diagnostic from that load, grouped, before and after the
`.json` and pairing work:

```
before  after
    46      0   is a `.json` file, which this compiler does not import yet
    13     13   a computed `require` or `import()` cannot be resolved
    12     14   not one of the node modules this compiler implements
     4     31   cannot resolve an optional peer dependency
```

The optional dependency went from fourth on four to first on thirty-one because
the graph reaches further, not because anything about it changed.

There is no incrementality and no caching across builds, and this is the one
place the whole-program decision costs something: every build reads and parses
every reachable file, 13.4 ms at 1,025 files because parsing is fast, and at
100,000 files it would not be small. Not building it, and not designing for it, is the
position. Whole-program compilation is what makes the static tier free,
the escape analysis, the representation fixpoint and the devirtualisation all
need every call site, and an incremental scheme that preserves those results
across an edit is a research project. Rust's query-and-fingerprint model exists
because rustc's analyses are per crate; this compiler's are per program by
design. The number that would justify starting is a real program where loading
is a visible fraction of a build, and 12.5 percent on a generated graph is not
it.

## What is refused, and why

Each of these was run, and the compiler's message is the one quoted.

- A computed `import()` or `require`: `a computed import() cannot be resolved
  ahead of time`. The module is compiled in, so a name only the running program
  knows has nothing to compile. This blocks a real shape, a plugin picked by
  name, a locale file picked by tag, and the folding under what is left is the
  answer to the bounded case.
- A value imported from a declaration with no implementation anywhere: `twice
  is declared in m.d.ts but its implementation is not compiled`. Layout from an
  assertion is a segfault on someone else's package.
- An import cycle whose files read each other as they run: `import cycle: a.ts
  -> b.ts -> a.ts`. Node throws a `ReferenceError` at run time for the same
  program; a cycle that closes through a function body, a type or a declaration
  compiles.
- A computed `new Worker(expr)`: refused where it is written, with the two
  spellings that work, because the file is compiled into the binary as an entry
  point.
- A `.json` named import, a `__proto__` key in one, and a mixed-type array in
  one: each refused with its rule, above.
- A file in a format that resolves and is not source: `./x.txt is a .txt file,
  which this compiler does not import yet`. No standard, no caller.
- A node module this compiler does not implement, `node:vm`, `node:repl`,
  `node:cluster` and the rest of `NODE_BUILTINS` that `MODULES` lacks: `is not
  one of the node modules this compiler implements`. The node surface is the
  API table's business rather than the graph's.
- A `ferrits:` name no surface answers: refused with the list of the ones that
  exist, because nothing on disk is ever called `ferrits:tui` and the resolver's
  message would be about a package.
- A bare specifier no package answers after the install: `cannot resolve
  not-installed-pkg from main.ts: Cannot find module`, which is also what an
  optional dependency guarded by `try` gets.

One more shape cannot work here and is not a refusal so much as an absence: a
`.js` or `.ts` config written by the program's user. The file does not exist
when the compiler runs, so there is nothing to compile and no type to fold. A
JSON config at a path known only at run time already works and is not a
module-graph question at all: `JSON.parse(readFileSync(p, "utf8"))` answers an
`unknown`, `typeof`, `Array.isArray` and a `null` comparison narrow it, and
`tests/modules/config` reads one the compiler never saw and stops at the check
that names the field when the shape is wrong. The advice for a program written
against this compiler is to make its config data rather than code.

## Prior art

Read from source. `oxc_resolver` at `c442f17`, whose `resolve` and
`resolve_dts` are two algorithms over one path cache. esbuild's
`handleGlobPattern` and `GlobResolveAST` in `internal/js_parser/js_parser.go`
and `__glob` in `internal/runtime/runtime.go`, which turn
``import(`./locales/${lang}.js`)`` into the glob `./locales/*.js` and a map
from path to thunk whose miss throws `Module not found in bundle`, relative
patterns only. rolldown, which uses `oxc_resolver` and whose
`rolldown_plugin_vite_dynamic_import_vars` is the Vite algorithm with its
constraints spelled out in `to_valid_glob`: the static part must start `./` or
`../`, must contain an extension, and a variable stands for one path segment.
bun's `StandaloneModuleGraph`, an embedded virtual filesystem under `/$bunfs/`
in the compiled executable, possible because JavaScriptCore ships with it.
perry, `@perryts/perry` on npm, whose `perry-hir/src/dynamic_import.rs`
const-folds an `import()` argument to a set capped at 64 paths or an
unresolved reason, over literals, ternaries, template literals by cartesian
product, module-level `const` bindings and parameters annotated with finite
string-literal unions. porffor, which has no module system at all and
tolerates an `ImportDeclaration` only when `importKind === 'type'`, a data
point that a compiler can go a long way without one. scriptc, whose
`--dynamic` embeds quickjs-ng at about 620 KB as a second world with its own
heap, every value crossing back validated. And zig, whose `@import` operand
must be comptime-known, the same refusal made here, and whose `.zon` is the
`.json` design already shipped by somebody.

Not read from source, and named as such: Rust's query-and-fingerprint
incremental model, Swift's binary module interfaces, Go's package-per-directory
with cycles rejected outright, and OCaml's `.mli` interfaces. The one that
bears on a decision here is Rust's, in the incrementality paragraph above, and
the argument there does not depend on a detail.

## What is left

**Folding a computed `import()` to a bounded set.** The design is recorded and
not built. Fold `import(e)` to a finite set of strings, resolve every member
ahead of time as an ordinary graph edge, and lower the call to a switch over
the set answering an already-linked namespace; what does not fold is a compile
error naming the expression and saying which forms do. Prior art agrees on
the mechanism and differs on the input. The argument for doing it here rather
than copying esbuild is that the set can come out of the type checker.
`Ty::StrLit` and `Ty::StrSet` exist in `crates/ferrits/src/ty.rs` today and are
already narrowed through `typeof`, a literal comparison and a `switch`, so
`import(`./readers/${kind}.ts`)` with `kind: "json" | "yaml"` folds to two
edges without the caller ever writing a literal. A glob cannot do that, and a
reader added to the directory but not to the type does not silently enter the
binary. Concretely, `Specs` records the expression instead of erroring. After
`infer` each site folds to a set or an unresolved reason, over a literal, a
ternary, a template over folding parts, a `const` binding transitively and any
expression typed `StrLit` or `StrSet`. The set is capped, perry uses 64, and
over the cap is an error naming the site and the count. Every member goes into
`Unit::deps` as its own `(String, Dep)`, so the order picks it up unchanged and
a `Dep::Wasm` or `Dep::Builtin` in the set works for free. The call lowers to
a switch whose default arm cannot happen when the type is exact and throws
`ERR_MODULE_NOT_FOUND` where the fold came from a widening. `Graph` needs no
new variant; what is new is a side table from the site to its set. A registry
keyed on every literal specifier in the program was rejected as folding without
the type: larger binary, later error, unable to name the site at fault. 14
sites in webpack's tree are this shape.

**The once-guard, which is also the fix for the divergence above.** A
statically imported module runs its body before the importer's; a dynamically
imported one runs at the first `import()` that reaches it, and node's order is
observable through a top-level side effect. A member that no static import
reaches gets its body behind a once-flag and the switch arm runs it on first
arrival; a member some static import already reaches is already ordered and
the guard folds away. Applied to today's literal `import()` and `require`, the same guard makes
`main first` print before `side body`.

**Resolving what a program can reach rather than what it mentions.**
`swcMinifyHtml` is dead in almost every build that includes it, and a graph
that resolved a `require` inside a function body only once something called
that function would never meet `@swc/html`. It interacts with the folding above
and is a design rather than a loader fix; it is written down so the next reader
starts from the measurement rather than from the twenty-line estimate.

**A fixpoint that revises.** The six helpers `clap-ts@0.3.0` stops on want an
inference that may revise an answer when something it rested on improves, which
is a different thing to build and to argue terminates from the one-shot rounds
built today.

**An engine for code the author never saw.** A CLI reading `app.config.js`
written by its user is the one case no folding reaches, and scriptc has shown
the shape: an opt-in interpreter as a second world, so a binary never silently
grows an engine. It is not a module-graph change but a second execution tier
with a boundary, a value representation and an ordering story of its own, and
it would share its answer with a wasm module whose bytes arrive at run time
([wasm.md](wasm.md)). A `.ts` config is strictly harder than a `.js` one,
because stripping types at run time needs a parser in the shipped binary and
this compiler's parser is Rust while its runtime is C. It should stop being
described as a thing nobody wants, and it is not attempted here.

**Incrementality.** Not built and not designed for, for the reason above.
