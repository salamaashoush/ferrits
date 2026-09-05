# The module graph: what it costs, what it gets wrong, and what to build

`crates/tsllvm/src/loader.rs` is the module graph and this is the record for changing it.
Everything below that carries a number was measured on this machine at a load
average under three, `RUNS=7` and the median taken, against **node 26.8.1**,
the version `mise.toml` pins. `benchmarks/modules/run.sh` reproduces the table
and `benchmarks/modules/gen.py` writes the sample.

Two things landed while this was being written, because the measurement found
them. They are described in their own sections and both are already committed.

---

## 1. What loading costs today

### There was no sample, which was the first finding

Nothing in this repository is a module graph. The largest multi-file program
under `examples/` is four files, the largest single file is 564 lines, and
`examples/` is single-file almost throughout. That is not a gap in the
benchmarks, it is a gap in the gates: `15670e4` fixed a closure in an imported
module that could never have compiled, and its own message says no gate caught
it because there was nothing multi-file to catch it with.

So the sample is generated. `gen.py` writes one graph twice, as `.ts` and as
`.mjs`, with the same file count, the same import edges and the same statements
in each file, so what the table compares is two loaders rather than two
languages. Each module imports the one before it plus two random earlier ones,
which reaches every module from the entry and gives the graph a real shape
rather than a chain's. The real-code half is `~/Workspace/clap-ts`, 7,963 lines
of somebody else's TypeScript.

### Where the time goes

`TSLLVM_PHASES` now splits the load. It reported one figure for the whole front
end before, so loading was inside the type checker's number and nothing said
which half of it moved. On the 1,025-file graph, milliseconds, median of three:

```
                    before      after
read                   1.0        1.0
parse                  4.1        3.8
semantic               2.8        2.8
renumber               0.1        0.1
scan                   0.4        0.8
resolve               15.7        4.7
order                  0.1        0.2
                    ------     ------
load                  24.2       13.4
candidate paths      27,522      3,058
```

**Resolution was two thirds of loading and is now a third.** What it was
spending is in section 2. What is left divides between parsing at 28 percent,
resolution at 35 percent and the semantic build at 21 percent, with reading the
files off disk at 7 percent and the topological sort at 1 percent.

The sort is worth naming because it is the part a reader expects to be the
problem. It is 0.2 ms over 1,025 files and 3,058 edges. Nothing about the graph
algorithm is worth touching.

### Loading is not where a compile goes

On the same 1,025-file graph, the whole build:

```
load    14.7 ms
infer   33 ms
mir     19 ms      4,097 bodies
rc      17 ms
emit    28 ms      6.5 MB of IR
```

Loading is 12.5 percent of the front end. On clap-ts, which is somebody else's
library and now compiles *and runs*, it is smaller again: the `examples/todo.ts`
CLI is 1.4 ms of load against 8 ms of type checking and 32 ms of everything
after it, which is **3.4 percent of a compile**, and resolution inside that is
0.1 ms across seven files and seventeen specifiers. **Halving what is left of
resolution would move a whole compile by two percent on the generated graph and
by nothing measurable on the real program.**

That CLI is also where the whole arrangement pays for itself, and the figure
belongs next to the loading ones because it is what they are spent on.
Median of fifteen runs of `todo --help`, at a load average of 4.5 so read the
ratios rather than the digits:

```
tsllvm, native      0.3 ms      565 KB binary
bun                12.5 ms
node, type-stripped 23.4 ms
/usr/bin/true       0.2 ms      the fork and exec floor
```

The output is byte-identical to bun's. **Startup is at the floor**, because
there is no graph to walk at run time: the work in the table above happened
once, when the program was compiled. That number is the reason section 3 recommends `oxc_resolver`
for what it knows rather than for what it costs, and the reason no cache,
mmap or parallel read is proposed here.

### A large graph that nobody here wrote

The generated sample controls the shape; webpack is the one that does not.
Installed fresh, 43 packages and 425,540 lines of JavaScript, of which 247,225
are webpack's own `lib`. `import webpack from "webpack"` reaches:

```
load: 101.0 ms (read 3.6, parse 43.0, semantic 31.3, renumber 0.6,
                scan 11.5, resolve 11.1, order 0.0)
  1,076 files, 11,457 KB, 4,112 specifiers, 3,925 resolved
```

**The graph is not what stops it.** Eleven megabytes across a thousand files
resolve and parse in a tenth of a second, resolution is 11 percent of that, and
the topological sort over 3,925 edges does not register. The shape of the cost
is the same as the generated graph's, at ten times the bytes: parsing 43
percent, the semantic build 31, resolution 11.

What stops it is `require("../schemas/WebpackOptions.json")`, and then the
things a whole-program compiler declines on purpose. Counted across those 43
packages: 73 computed `require`, 14 computed `import()`, 27 `eval` or
`new Function`, 127 `delete` of a property, 4 `new Proxy`. Section 6 folds some
of the first two and nothing reaches the rest. **webpack is a module loader, so
compiling it is asking a closed world to host an open one**, and it is the
wrong target for that reason rather than for any number here. It is a good
sample precisely because nobody wrote it for this.

It also ships `main: lib/index.js` beside `types: types.d.ts` and 393 `.d.ts`
files, which is section 4's pairing, so it is a ready-made fixture for that
work whatever happens to the rest of it. **24 of its 43 packages ship that same
pair**, so the pairing is not an edge case in a dependency tree; it is the
majority of one.

### What actually blocks it, counted twice

Every diagnostic from that load, grouped, before any of this work and after:

```
before  after
    46      0   is a `.json` file, which this compiler does not import yet
    13     13   a computed `require` or `import()` cannot be resolved
    12     14   not one of the node modules this compiler implements
     4     31   cannot resolve an optional peer dependency
```

The format gap was bigger than everything else together and is gone: `.json`
is a compile-time constant now. 77 `.json` specifiers appear across those 43
packages and 18 of them are `package.json`, usually to read a version string.
The graph also reaches further than it did, 1,300 files and 13.1 MB against
1,076 and 11.5, because the declarations and the JSON are loaded too.

**The order changed with the numbers, which is why they are counted twice.**
The optional dependency was fourth on four diagnostics and is now first on
thirty-one: `@swc/core`, `@swc/css`, `@swc/html`, `esbuild`, `uglify-js`,
`lightningcss`, `postcss`, `html-minifier-terser` and `@minify-html/node`,
each named twice because the code reads the package and then its
`package.json` for a version. Every one is declared optional and guarded by a
`try`.

Nothing about the cost or the typing argument below changed, so this is not a
reversal. What changed is that it is no longer competing with a bigger item.

The node modules are the API table's business rather than the graph's.

### An optional dependency that is not installed

The four unresolvable ones are a pattern this document had not seen, and they
are not a webpack quirk:

```js
try {
  swcMinifier = require("@swc/html");
} catch (err) {
  return { /* not installed, degrade */ };
}
```

`@swc/html` is declared `{"optional": true}` in that package's
`peerDependenciesMeta`, along with five others. Node never resolves it unless
the branch runs, and the `catch` is there precisely because it usually is not
installed. **Here it is a hard compile error and the build stops**, on a
package node runs without complaint.

The obvious answer is that an unresolvable specifier a manifest declares
optional is absent rather than missing: compile the `require` to a throw of
`MODULE_NOT_FOUND` and let the written `catch` take it, which is what node does
at that line. **That was costed at twenty lines here and both halves of the
estimate were wrong.** What the work found:

**It is not twenty lines.** The builder has never synthesised a throw. Every
`Term::Throw` in the MIR comes from a source `throw`, and an `Error` is a
`Ty::Class` built through the class machinery rather than a runtime helper. A
throw with no AST behind it therefore needs a new runtime function, a row in
`crates/tsllvm/src/rt/`'s table that is `NORETURN` and pointedly not `NOUNWIND`, a call site
in the builder, and a seed into `mir::unwinding_bodies` exactly as the wasm
wrappers need one. Call it a hundred and fifty lines across six files.

**And it would buy less than it looks.** `tsc` accepts the guarded `require`
and rejects the static `import` of the same missing module, which is node's own
rule, and it accepts the first one *because `require` is typed `any`*. This
compiler has no `any`. So `const x = require("optional")` has no type to give
`x` here even in principle, for the same reason an untyped `.js` parameter is
refused, and the pattern only reaches code that discards the value.

Both were measured: `tsc --strict` exits 0 on the guarded `require` of a
package that is not installed and reports `TS2307` on
`import * as m from` the same specifier.

**So the ranking changes.** The cheap version is not cheap and helps only a
program that ignores what it required. The version worth having is a different
idea entirely: **resolve what the program can reach rather than what it
mentions.** `swcMinifyHtml` is dead in almost every build that includes it, and
a graph that resolved a `require` inside a function body only once something
called that function would never meet `@swc/html` at all. That is a real
design, it interacts with section 6's folding, and it is not a twenty-line
change to the loader. It is not attempted here and it is written down so the
next reader starts from the measurement rather than from the estimate.

### Against node

`benchmarks/modules/run.sh`, `RUNS=7`, median, milliseconds. `total` is the
whole process, which for us is a compile and for an engine is a load and a run.
`graph` is that minus the same engine on a one-file program printing the same
answer, so it is what the graph itself cost; ours comes from the compiler's own
clock and needs no subtraction.

```
 files  specs   tsllvm  graph    node  graph  node.ts  graph     bun  graph
     1      0      0.6      -    10.6      -     22.2      -    13.3      -
    17     40      2.0    0.2    13.1    2.5     34.3   12.1    16.5    3.2
    65    181      6.1    0.8    19.3    8.7     51.8   29.6    19.9    6.6
   257    755     24.7    3.2    33.2   22.6     96.3   74.1    28.5   15.2
  1025   3058    121.3   13.0    72.1   61.5    230.9  208.7    54.0   40.7
```

**On graph work alone we are 4.7 times faster than node at 1,025 files and 16
times faster than node reading the same graph as TypeScript.** That margin
holds at every size. A second run at a load average of 4.6 gave 13.2, 62.7 and
213.8 for the three graph figures at that size against 13.0, 61.5 and 208.7
here, so the table reproduces and the ratios are not an artefact of one quiet
moment.

**The bun column does not reproduce and should not be quoted.** Its floor
moved from 13.3 ms to 19.0 between runs, and subtracting a floor that noisy
from a total of the same order gave a negative graph cost at 65 files. Bun is
somewhere between two and three times slower than us on graph work and this
harness cannot say more than that; measuring it properly wants bun's own
timing rather than a subtraction. `node.ts` is the honest
comparison for a program written in TypeScript, and it is the column where node
is worst: stripping types off 1,025 files costs it 208.7 ms against our 13.0.

The `total` column says something different and it should be read as such. Up
to 257 files a whole compile beats node's whole run. At 1,025 it does not, at
121.3 ms against 72.1, because at that point we are generating 6.5 MB of IR and
node is not generating anything. What comes out the other side is a binary that
starts in under a millisecond, which is the trade this compiler exists to make,
but it is a trade and the table should not be quoted as though it were not.

---

## 2. The nine stats a specifier cost, and why

`as_file` built a candidate list and asked the filesystem about each in turn.
That list appended each of the eight source extensions *before* it tried the
path the specifier actually wrote, so `./m.ts` asked for `./m.ts.ts`,
`./m.ts.tsx`, `./m.ts.mts` and five more before asking for `./m.ts`.

Measured per specifier style on a 257-file graph, 755 specifiers, before:

```
./m.ts     6,795 probes   9.0 per specifier   resolve 4.6 ms
./m.js       755 probes   1.0 per specifier   resolve 1.3 ms
./m          755 probes   1.0 per specifier   resolve 1.3 ms
```

Only the explicit extension was pathological, and it is pathological for the
one style this project's own examples are written in. `./m.js` was already at
one probe because the `.js` to `.ts` rewrite is tried first, and bare `./m` was
already at one because `ts` is the first entry in `SOURCE_EXTS`.

Ordering is the fix, not caching. The literal path now goes after the `.js` to
`.ts` rewrites and before the extensions are appended. Those rewrites have to
stay in front, because `./m.js` meaning the `./m.ts` it was compiled from is
what `moduleResolution: nodenext` does and what every published package is
written against. After the change all three styles cost one probe,
`tests/modules/basic` went from 18 candidate paths to 2, and clap-ts is
unchanged at 14 because it writes `.js` throughout and was already optimal.

This is committed as `2c3094d`. `just conformance` are green either
way, which is the point: the old order was not protecting anything.

**A trap for whoever changes this next.** The only behaviour that moved is that
`./x.ts` now finds `x.ts` where a file named `x.ts.ts` beside it would
previously have won. Do not "simplify" the rewrite table out of the front of
the list to make the ordering uniform; that table is the nodenext rule and
removing it breaks every package on npm.

---

## 3. The problem space

Six questions a module graph has to answer. For each: what node does, what it
costs node, and what seeing the whole program first makes possible.

### Specifier resolution

**Node** resolves at run time, per specifier, per process start. It stats a
candidate list, reads `package.json` files up the `node_modules` chain and
caches nothing across processes. Section 1 measures what that costs: 61.5 ms of
node's startup on 1,025 modules is resolution, reading and linking together.

**Here** every specifier is resolved once, at build time, and the answer is
compiled in. The run-time cost is zero, not smaller. This is already true and
is the largest single margin in the table.

The thing whole-program compilation makes possible that node cannot have: **the
resolution can fail the build.** Node discovers a missing module when control
reaches the import, which for a lazily imported module can be in production. A
compiler that resolves everything ahead of time turns that into a compile
error, and the same property is what makes section 6 possible at all.

### File formats

`.ts`, `.tsx`, `.mts`, `.cts` and their JavaScript spellings are source.
`.wasm` is compiled by `crates/tsllvm/src/wasm/` and held by index on `Graph::wasm`. `.d.ts`
is types with no code. `.json` and raw text are not handled at all. Section 4
is the whole of this.

### Cycles

**Node** allows them, with a partially initialised namespace: a module in a
cycle sees its importer's bindings as uninitialised until they are assigned,
and a top-level read of one throws a `ReferenceError`. Real code relies on this
working when the reads happen inside functions called later.

**Here** a cycle is a compile error naming the files in it, because the loader
needs a dependency-first order and there is none.

That refusal is correct today and will not survive contact with npm. A cycle
between two modules that only reference each other from inside function bodies
is common and harmless, and node runs it. The whole-program answer is available
and better than node's: with every binding and every call site in hand, the
compiler can tell a cycle whose cross-edges are all inside function bodies
(safe, order does not matter, break the cycle anywhere) from one with a
top-level read across the cycle (genuinely ordered, and node would throw).
A cycle of the first kind should compile; one of the second should be a
compile error saying which
read at which line, which is strictly better than node's run-time
`ReferenceError`. **This is the highest-value correctness item in this
document and it is not in the recommended order below only because dynamic
import blocks more programs.**

### Evaluation order

Dependency-first, depth first, in the order the specifiers are written. This
matches node and is observable through a top-level side effect;
`tests/modules/reexport` is the test. Nothing here needs changing, and the
0.2 ms the sort costs on 1,025 files says nothing here needs optimising either.

### Incrementality and caching

**Node** has none across processes and needs none: it never compiles.

**Here** there is none either, and this is the one place where the whole-program
decision genuinely costs something. Every build reads and parses every
reachable file. At 1,025 files that is 13.4 ms, which is small, and the reason
it is small is that parsing is fast; at 100,000 files it would not be.

The honest position: **do not build incrementality yet, and do not design for
it.** Whole-program compilation is what makes the static tier free, and the
escape analysis, the representation fixpoint and the devirtualisation all need
every call site. An incremental scheme that preserves those results across an
edit is a research project in itself, and the query-and-fingerprint model that
Rust uses exists because rustc's analyses are per-crate and ours are per
program. Section 7 says more. The number that would justify starting is a real
program where loading is a visible fraction of a build, and 12.5 percent on a
generated 1,025-file graph is not it.

### Dynamic imports

Section 6.

---

## 4. Types, which is the part that is actually broken

This is the section that changes what the loader is. Everything above is about
speed and the speed is fine.

A TypeScript compiler needs two answers for one specifier: the file that runs,
and the file that describes it. `loader.rs` returns one path and picks between
them, and it picks wrong.

### Three programs node runs and this compiler refuses

Each was run, not reasoned about.

**A `.js` beside its `.d.ts`.** `m.js` holds `export function twice(x) { return
x * 2 }`, `m.d.ts` holds `export declare function twice(x: number): number`,
and `main.ts` imports `./m.js`.

```
tsllvm:  error: `twice` is declared in m.d.ts but its implementation is
                not compiled
node:    42
```

**A package shipping `main` and `types`.** `acme` has `main: index.js`,
`types: index.d.ts`, and both files.

```
tsllvm:  error: `greet` is declared in index.d.ts but its implementation is
                not compiled
node:    hi world
```

**A tsconfig `paths` alias.** `baseUrl: "."`, `paths: { "@lib/*":
["src/lib/*"] }`, and `import { answer } from "@lib/util"`.

```
tsllvm:  error: cannot resolve `@lib/util`
```

The first two have one cause. `as_file`'s `(".js", ".d.ts")` rewrite returns
the declaration and drops the implementation standing next to it, and then
`infer` correctly refuses to call into a file with no code behind it. The
diagnostic is accurate about what happened and useless about what is wrong: the
implementation was found and thrown away.

**A declaration and an implementation are not alternatives. They are a pair.**
`Dep::File(FileId)` cannot express that, and that is the structural change this
document is asking for.

### Packages, where one of these is silent

A bare specifier walks `node_modules` from the importing directory, trying
`<pkg>` and then `@types/<pkg with / turned into __>` at each level, and reads
the manifest with `pkg_entry`. `exports` wins where it exists, otherwise the
fields `module`, `main`, `types`, `typings` in that order. The `@types`
mangling is there and right. Two things after it are not.

**An `exports` subpath pattern does not resolve.** `export_target` matches the
key exactly, so a package publishing `"./*": "./dist/*.js"`, which is most of
them, answers nothing for `star/util`:

```
tsllvm:  error: cannot resolve `star/util`
node:    2
```

**And the condition order is ours rather than the package's.** `conditions`
walks a fixed list, `types`, `typescript`, `import`, `module`, `node`,
`require`, `default`, and takes the first key the object happens to have. Node
walks *the object's own keys in order* and takes the first whose condition is
active. For `{ "node": "./node.js", "import": "./import.js" }` those disagree:

```
tsllvm:  import condition
node:    node condition
```

**That one is a silent divergence and it is the most serious thing in this
document.** Nothing is refused and nothing is reported; a different file is
compiled in. `CLAUDE.md` is unambiguous that the alternative to a divergence is
stopping and never an approximation, and a fixed preference list over someone
else's ordered object is exactly an approximation. It is also not fixable by
reordering the list, because the order is a property of each package rather
than of this compiler.

This is the strongest single argument in section 5. `oxc_resolver` implements
the ordered walk, the subpath patterns and the `imports` map, and none of the
three is a feature anybody here wants to own.

**A declaration's own imports are followed, and the order lets them resolve.**
`parser.d.ts` writes `CommandDef` and means the interface `types.d.ts` exports,
reached through a specifier naming `./types.js`. Two things had to be true for
that: an export is looked up across the pair rather than on the code half
alone, and a file is ordered after the declaration beside each of its
dependencies, or the declaration holding the type is collected last and every
name in it reads as unknown. Both are in `deps_of` and `export_of`.

A fourth kind of gap, for completeness: `@types/node`'s `index.d.ts` is 82
`/// <reference path="..." />` directives and no imports. The loader follows
none of them, so the package that is 89 files and 50,704 lines loads as two
files and 5 KB. Nothing depends on this today because the node surface is
`crates/tsllvm/src/api/`, but any package whose `types` entry is written that way is silently
empty rather than refused.

### What the shape should be

`Dep::File(FileId)` becomes a pair. The names matter less than the rule:

```rust
pub struct Module {
    /// The file with code in it. `None` for a package that ships
    /// declarations only, which is an error to call into and fine to
    /// import types from.
    pub code: Option<FileId>,
    /// The file that types it, when it is not the code file itself.
    pub types: Option<FileId>,
}
```

- `./m.ts` is `code: m.ts, types: None`. The file types itself; nothing changes
  and this is nearly every import in every program here today.
- `./m.js` beside `m.d.ts` is `code: m.js, types: m.d.ts`.
- `acme` is `code: index.js, types: index.d.ts`.
- A `.d.ts` with nothing beside it is `code: None, types: m.d.ts`, which is
  what `Unit::declaration` means today and where the existing refusal belongs.

`infer` reads the declaration for signatures and `build` compiles the
implementation. What is refused now stays refused, narrowed to the case the message was
written for: a declaration with no implementation anywhere. The rule the module
work was written against stands and gets sharper, because now there is
something to hold the assertion against: **a `.d.ts` beside a `.js` is an
assertion, not a proof**, and every value crossing that boundary is trusted for
calling and unproven for layout.

### What the pair reaches, and what it does not

The published `clap-ts@0.3.0` is the honest test: `main: dist/index.js`,
`types: dist/index.d.ts`, and an `exports` map with a `types` condition per
subpath, which is exactly the shape 24 of webpack's 43 packages have.

The pairing works on it. Thirteen files load, every `.js` finds the `.d.ts`
beside it, and the surface types. What is left is fourteen diagnostics and all
of them say the same thing:

```
function readEnv(name)                       parameter needs a type annotation
function makeSpec(key, def, argsOverrideSelf)
function registerAliases(aliases, spec, longs, shorts)
constructor(message)
```

**Every one is an internal helper, and a `.d.ts` describes only the public
surface.** `readEnv` and `makeSpec` are not exported, so nothing declares them
anywhere; the shipped JavaScript is the only description of them and it has no
types in it. This is not a gap in the pairing. It is the ceiling the pairing
runs into, and it is worth stating plainly because "24 of 43 packages ship the
pair" reads like 24 packages become usable and that is not what it means.

So the pair buys **calling into** a JavaScript package, and it does not buy
**compiling** one, because compiling one means compiling its internals.

The whole-program answer is the dual of `infer_returns`, and it is now
attempted: **an unannotated parameter is inferred from its call sites**, in
`infer_params` beside it in `crates/tsllvm/src/infer/check.rs`. Every call site is in hand by
construction, which is the assumption an ordinary TypeScript checker cannot
make.

Types travel forward from the declaration, which pins the exported signatures,
rather than out of a constraint system. Each round settles the helpers reached
from whatever settled last, and a call written inside a function whose own
parameters are still unknown says nothing until the round that settles that
function. Every call site has to agree, a literal is widened to its base type,
and anything the walk cannot settle keeps the diagnostic it had, which is what
makes the whole thing additive: a parameter with no annotation is an error
before any of it runs.

**Fourteen was the cap, not the count.** `Infer::err` stops at twenty
diagnostics, so "fourteen and six" above is what fit. Across the four `.js`
files that load, **196** parameters have nothing to say for them, and **190**
of those now have a type. All fourteen named above are gone; the last of
them is `constructor(message)`, which `class_typed_by` reaches by doing for a
class what `typed_by` does for a function. A declared class also carries its
fields, because a compiled one writes `this.count = start` in its constructor
and declares nothing.

**A generic function is declared next door too.** `tsc` erases `<T>` with
everything else, so `defineCommand<const T extends ArgsDef>` arrives as a plain
`function defineCommand(def)` and the declaration's `T` resolved against
nothing. `GenericFn` now carries the body apart from the signature, the
signature staying the declaration's, and `collect_fns` looks next door for the
type parameters the `.js` cannot have. That was ten of the sixteen left on
`clap-ts@0.3.0`, six of them `unknown type T` and four `keyof` on the `number`
it fell back to.

**An empty container takes its type from what is put into it.** 53 of these
are in the same `dist`, 35 `= []`, 10 `new Map()`, 4 `new Set()` and 4
`new WeakMap()`, each of which this compiler refuses by name. `filled_with`
reads `lines.push(s)` instead, over the file's nodes so a write inside a lambda
counts and by symbol so a `lines` in one function says nothing about a `lines`
in another. It settles in the same rounds as a parameter and drives them
jointly: a write's argument cannot be typed until the names around it have
types.

**A value is followed into the calls it is handed to.** `clap-ts`'s parser
threads one `state` through every helper, so `state.warnings.push(msg)` is
written inside `applyFlagOnly(spec, negated, state)` where `state` is a
parameter and therefore a different symbol. `carried_to` follows the value one
call at a time, which is exact rather than an alias analysis: the call says
which parameter the value became, and this compiler has every call. A value
that reaches a field, a container or a closure on the way is not followed.

### What actually caps this, which is not missing information

`clap-ts@0.3.0` stops at **eight** diagnostics over six helpers:
`applyFlagOnly`, `byDisplayOrder`, `fail`, `formatFlagForError`,
`handleHelpRequest` and `renderAlignedEntries`. Every one is the same thing,
and it is not that the `dist` fails to say:

**Nothing here revises.** A parameter settles once and is frozen; an
unannotated return is read once and never read again. That is what makes the
loop terminate and what makes the whole mechanism additive, and it is also the
ceiling. `resolveHelpTarget`'s parameters settle in one round, so its body is
walked in the next, so `return { command, parentNames }` was read a round
before those two names had types, and the shape of numbers it answered is the
one it keeps. Downstream, `handleHelpRequest(target.command, ...)` reports
being passed a number.

Two ways out were tried and measured, and both are recorded here because they
look obviously right and are not:

- **Hold `infer_returns` until the body has been walked once.** Eight
  diagnostics became twenty. Delaying it leaves every caller reading `void`
  for a round, and the cascade stalls before it starts.
- **Let an unsettled container answer `never` rather than the `number[]` its
  refusal falls back to.** Also twenty. Fewer wrong answers means fewer
  answers, and a function settles only when every one of its parameters has
  one, so a single placeholder holds up the whole signature and everything
  under it.

Getting the last six wants a fixpoint that may *revise* an answer when
something it rested on improves, which is a different thing to build and a
different thing to argue terminates. It is not a small change to this one and
it should not be made to look like one.

### The source a package can ship instead

The ceiling above is `tsc`'s doing rather than any package's, so the way past
it is for a package to publish what it was built from. The resolver activates
a **`source`** condition, first in `condition_names` and first in
`main_fields`, which is Parcel's spelling of this rather than one invented
here.

Measured before building it: across **132 packages**, the condition names that
appear in `exports` are `default` 46, `types` 36, `require` 19, `import` 17,
`node` 5, `browser` 4, `module` 3, `react-native` 2 and `bun` 1. **`source`
appears nowhere**, and no package carries a top-level `source` field either.
Nine of 124 ship usable TypeScript at all, and eight more ship only
`*.test-d.ts` files, which are noise. So this buys nothing from the registry as
it stands and costs nothing either: a package without the key resolves exactly
as it did.

It is there so a package can opt in, and `clap-ts@0.4.0` is the first that
does. `src` in `files`, a `source` condition ahead of the others in each
`exports` entry, and a top-level `source` field. An `exports` object is ordered
and the package decides which condition wins, so node and bun still take
`import` and `tsc` still takes `types`.

**The result, on the package as installed from npm:**

```
clap-ts@0.3.0    13 files    20 diagnostics   14 of them an internal helper
clap-ts@0.4.0     7 files     0 diagnostics   compiles, and the binary runs
```

`hello world`, byte-identical to node and bun. That is a program depending on a
registry package, compiled to a native binary.

### JSR ships the source already

`jsr.io` publishes TypeScript as the artifact, and through its npm
compatibility registry a package arrives with both halves side by side.
`@jsr/std__encoding@1.0.11` is 35 `.ts`, 20 `.js` and 18 `.d.ts`, with
`base32.ts` beside `base32.js` under the same stem.

**Nothing had to be built for this.** The `exports` map names `./base32.js` and
the `.js` to `.ts` extension alias already applies to an `exports` target, so
the source is what loads: `base32.ts` and `_types.ts`, no `.js` anywhere. What
stops that package today is the type system rather than the graph, at
`ReturnType<Uint8Array["slice"]>`.

Worth knowing before anyone designs a heuristic that maps a `dist` path back to
a `src` one: for JSR there is nothing to map, and for everyone else the
`source` condition says it without guessing.

### Formats, one row each

| format | resolved by | what the types say | what is emitted |
| --- | --- | --- | --- |
| `.ts` `.tsx` `.mts` `.cts` | literal, then extension rewrite | the file's own | statements in the one MIR module |
| `.js` `.mjs` `.cjs` alone | same | inferred, weakly | the same, at whatever the inference reached |
| `.js` with a `.d.ts` | pair, above | the declaration's | the implementation's code |
| `.d.ts` alone | pair with `code: None` | the declaration's | nothing; calling it is an error |
| `.wasm` | `Dep::Wasm`, by index | the module's type section | native functions, `crates/tsllvm/src/wasm/emit.rs` |
| `.json` | not handled | not handled | not handled |
| raw text | not handled | not handled | not handled |

### `.json`, which should be a constant

Today:

```
tsllvm:  error: cannot resolve `./conf.json`
node:    acme 8080
```

The diagnostic is wrong twice over. The file resolves fine; it is the format
that is not handled, and the project's own contract says an unsupported
construct is an error naming it. `cannot resolve` sends the reader to look for
a missing file.

The design, and it is not node's:

**A `.json` import is parsed at build time and becomes a constant with a
structural type.** `import conf from "./conf.json"` gives `conf` a `Shape` with
`name: string` and `port: number`, laid out by the same machinery that lays out
an object literal, and `conf.port` is a load from a constant at a known offset.
There is no parse at startup and no `JSON.parse` in the binary.

That is strictly more than node has. Node parses the file at load and hands
back `any`; here the field names and their types are known, `conf.prot` is a
compile error, and the cost at run time is zero. `Json` in `loader.rs` already
parses enough for `package.json` and would need numbers and booleans kept
rather than discarded, which is the `Json::Null` arm that currently throws them
away.

Two rules to settle before building it. An array of mixed types has no single
element type and should be an error naming the index rather than widening to
something dynamic. And `import attr from "./x.json" with { type: "json" }` is
the form node requires; accept it, and accept the bare form too, because
TypeScript's `resolveJsonModule` writes it without the attribute.

Raw text imports have no standard behind them and no caller here. Leave them
out and refuse them by name.

---

## 5. `oxc_resolver`, honestly evaluated

Read from source at `~/Workspace/vendor/oxc-resolver`, commit `c442f17`,
version 11.24.3.

### It does not conflict with the oxc pin

**`oxc_resolver` depends on no `oxc_*` crate at all.** It is a standalone crate
that happens to share the organisation's name. That `=0.147.0` pin across
allocator, ast, parser, semantic, span and syntax has nothing to agree or
disagree with. The brief's concern here does not apply, and that is worth
writing down because the name invites the assumption.

### What it costs

Against what tsllvm resolves today, **it adds 33 crates**: `dashmap`,
`rustix`, `simd-json`, `serde`, `serde_json`, `indexmap`, `tracing`,
`thiserror`, `once_cell`, `fast-glob`, `parking_lot_core` and twenty-two
more. A clean release build of it is 3.3
seconds of wall clock on 32 cores and about 21 CPU-seconds.

That is the real objection, and it is a positioning one rather than a technical
one. This compiler has eight dependencies, forbids `unsafe_code`, and says in
`Cargo.toml` that every pointer trick lives under `runtime/` where C can be
held to it by the warning set. Several of the 33 contain `unsafe` and one of
them is a SIMD JSON parser. `forbid(unsafe_code)` is per-crate and does not
reach a dependency, so nothing breaks; what changes is that the claim gets
quieter.

### What it costs per specifier, which is not the argument

755 specifiers on a 257-file graph, three specifier styles, both resolvers
answering identically on all 755:

```
                                     ./m.ts   ./m.js    ./m
ours, after section 2                  0.90     1.03    0.83   ms
oxc_resolver, one resolver, cold       0.37     0.47     0.57  ms
oxc_resolver, a resolver per call      8.65     8.95     9.09  ms
oxc_resolver, cache already warm       0.13     0.18     0.16  ms
```

The second row is the one a compile has: one resolver, every specifier met
once, cache starting empty. It is 1.5 to 2.4 times faster than ours, which on
this graph is half a millisecond, on a compile that takes 24.7 ms. **The fourth
row should not be quoted.** It measures resolving the same specifier twice and
a single compile never does that; it is in the table only because it is the
number a naive benchmark produces and somebody will otherwise produce it.

The third row is what happens if the resolver is constructed per call. It is
ten times slower than doing it by hand. Whoever wires this up must build one
`Resolver` for the whole load and keep it.

### What it buys, which is the argument

`resolve_dts`. It is a second entry point beside `resolve`, implementing
`ts.resolveModuleName` under `moduleResolution: "bundler"`, and its own header
lists the ways it differs from the run-time algorithm: a two-pass
`node_modules` walk taking TypeScript and `@types` across all ancestors before
JavaScript, `@types` name mangling, TypeScript extension substitution,
`typesVersions`, and ignoring `types`/`typings`/`main` when `exports` exists.

Against the three programs in section 4:

```
                          tsllvm today      oxc resolve   oxc resolve_dts
./m.js beside m.d.ts      error             m.js          m.d.ts
acme with main + types    error             index.js      index.d.ts
@lib/util via paths       cannot resolve    util.ts       util.ts
```

**It answers exactly the pair the section 4 shape needs, from two calls on one
resolver.** It also brings `tsconfig.json` with `extends`, `baseUrl`, `paths`
and project `references` resolved transitively, plus `exports` and `imports`
maps with condition ordering, which `loader.rs::conditions` approximates with a
fixed list of seven names.

### Recommendation

**Adopt it, for `resolve_dts` and tsconfig, and say plainly that speed is not
the reason.** Resolution is under 5 percent of a compile after section 2; nobody
should trade 33 dependencies for half a millisecond. What is being bought is
that a TypeScript compiler currently cannot consume a JavaScript package with
types, cannot read a `paths` alias, and gets `exports` conditions right by
coincidence. Those are the cases every real dependency is made of, and the long
tail behind them is large, specified elsewhere, and no fun to own.

Wire it as one `Resolver` built once per `load`, `resolve` for the code path
and `resolve_dts` for the types path, feeding the `Module` pair from section 4.
Keep `Dep::Wasm` ahead of both: a `.wasm` file wins over the `add.wasm.d.ts`
sidecar beside it, and that rule is already load-bearing.

**Rejected: replacing the hand-written resolver for speed.** It loses on the
numbers above, 0.5 ms against 33 crates, and would have been the wrong reason
to do the right thing.

**Rejected: keeping the hand-written resolver and adding the pairing by hand.**
It is not much code for the three cases in section 4, and that is the trap: the
three cases are what got measured, not what exists. `typesVersions`, the
two-pass `@types` walk, `exports` condition ordering and tsconfig `extends`
chains are each small and there are dozens of them. The current 200 lines
already gets all three programs in section 4 wrong in 193 lines.

---

## 6. Dynamic imports

`import(expr)` where `expr` is not a literal is a compile error today, and
`README.md` says so. That refusal is right and it is not enough.

### What the options actually are

**Close over every reachable module and select at run time.** Compile every
module under some root, emit a map from specifier string to a thunk, and let
`import(e)` look up. This is what bun does for `bun build --compile`: its
`StandaloneModuleGraph` embeds a virtual filesystem under `/$bunfs/` in the
executable and dynamic imports resolve against it. **Rejected.** Bun can do
that because it ships JavaScriptCore and can evaluate a module it did not plan
for. There is no engine here. Worse, "every reachable module" is unbounded: the
root is a directory, not a graph, and the binary grows to whatever is under it.

**Vendor an interpreter for the miss case, as an opt-in island.** This was
rejected here on `NEXT-WASM.md` section 7's ground, that it is a positioning
decision and nothing has asked. **Half of that is no longer true and the
section is corrected rather than left standing.**

scriptc has shipped it. `--dynamic` embeds quickjs-ng, which its own
documentation puts at about 620 KB, as a second world with its own heap and
microtask queue; every value crossing back into static code is validated, so a
lying type is a catchable `TypeError` rather than corruption, and the default
stays static so that "a binary never silently grows an engine". It runs npm
dependencies' shipped JavaScript and `any`-typed code.

That is a real answer to a real shape, and it is the only answer to one case:
**a program that must run code its author never saw.** A CLI reading
`app.config.js` written by its user is the example, and no amount of folding
reaches it, because the file does not exist when the compiler runs.

It stays out of scope *here* because it is not a module-graph change: it is a
second execution tier, with a boundary, a value representation and an ordering
story of its own, and section 6's folding is what makes it needed rarely rather
than always. But it should stop being described as a thing nobody wants.
`NEXT-WASM.md` section 7 makes the same argument about a wasm module whose
bytes arrive at run time, and the two would share the answer.

**A `.ts` config is strictly harder than a `.js` one**, and the difference is
worth stating before anyone scopes it. An engine runs JavaScript. Stripping
types from a `.ts` file at run time needs a parser in the shipped binary, and
this compiler's own parser is Rust while its runtime is C, so the parser is not
already there the way the wasm decoder is.

**Refuse everything non-literal, with a diagnostic.** What happens today. It is
honest and it blocks a shape real programs use: a plugin picked by name, a
locale file picked by tag, a driver picked by config.

**Const-fold the specifier to a bounded set and register every member as a real
edge.** The recommendation.

### The recommendation, and why it can be better here than anywhere

Fold `import(e)` to a finite set of strings. Resolve every member ahead of
time, load each as an ordinary graph edge, and lower `import(e)` to a switch
over the set answering an already-linked namespace. Nothing is loaded at run
time because everything in the set is already compiled in. What does not fold
is a compile error naming the expression and saying which forms do fold.

The prior art agrees on the mechanism and differs on the input.

- **esbuild** turns ``import(`./locales/${lang}.js`)`` into the glob
  `./locales/*.js`, expands it at build time, and emits `__glob`, a map from
  path to thunk whose miss throws `Module not found in bundle: <path>`. It
  requires the pattern to start `./` or `../`.
- **rolldown and Vite** do the same and publish the constraint set:
  the static part must start `./` or `../`, must contain a file extension, and
  a variable stands for one path segment only, never crossing a `/`. Its
  helper rejects a miss with `Unknown variable dynamic import`.
- **perry** is closest to what is proposed here. `perry-hir/src/dynamic_import.rs`
  const-folds the argument to `Resolution::Set(Vec<String>)` or
  `Resolution::Unresolved(String)` carrying a reason, caps the set at 64 paths,
  and folds string literals, ternaries, template literals by cartesian product,
  module-level `const` bindings transitively, and parameters annotated with
  finite string-literal unions.

**The last of those is the one this compiler is already built for.** `Ty::StrLit`
and `Ty::StrSet` exist in `crates/tsllvm/src/ty.rs` today. A specifier does not have to be a
syntactic template literal to fold; it has to have a type that is a finite set
of strings, and the type checker already computes that and already narrows it
through `typeof`, a literal comparison and a `switch`. So

```ts
function load(kind: "json" | "yaml" | "toml") {
  return import(`./readers/${kind}.ts`);
}
```

folds to three edges without the caller ever writing a literal, and

```ts
const name = pickReader();          // : "json" | "yaml"
const m = await import(`./readers/${name}.ts`);
```

folds to two. A glob cannot do this, because a glob is a string pattern and
this is a type. **That is the argument for doing it here rather than copying
esbuild: the set comes out of the type checker, so it is exact rather than a
directory listing, and a reader added to the directory but not to the type does
not silently enter the binary.**

The first program to make pass, which node runs and this compiler refuses:

```ts
// readers/json.ts and readers/yaml.ts each export `read(): string`
async function load(kind: "json" | "yaml"): Promise<string> {
  const m = await import(`./readers/${kind}.ts`);
  return m.read();
}
console.log(await load("json"));
console.log(await load("yaml"));
```

```
node:    json reader / yaml reader
tsllvm:  error: a computed `import()` cannot be resolved ahead of time
```

`kind` is a `StrSet` of two members before the fold ever runs, so the set is
two and both are reachable. The message is also the one section 6 complains
about: it says the compiler gave up and not what would have worked.

Concretely:

1. `Specs` stops erroring on a computed `import()` and records the expression.
2. After `infer` has types, fold each site to a `Set` or an `Unresolved(reason)`.
   Literal, ternary, template over folding parts, a `const` binding
   transitively, and any expression whose type is `StrLit` or `StrSet`.
3. Cap the set. Perry uses 64. Over the cap is an error naming the site and the
   count, not a silent fallback.
4. Every member becomes an edge in `Graph`, resolved and loaded normally, so a
   member that does not exist is a compile error the way a static import is.
5. `import(e)` lowers to a switch on the folded value returning the namespace,
   in a resolved promise. Every arm is already linked.
6. The default arm cannot happen if the type is exact. Where the fold came from
   a widening, it throws the error node throws, `ERR_MODULE_NOT_FOUND`, which
   is what perry's runtime fallback does.

**`Graph` needs no new variant for any of this**, which is the part worth
knowing before starting. A folded member is a specifier string like any other,
so it goes in `Unit::deps` as its own `(String, Dep)` and the topological order
picks it up unchanged. What is new is a side table from the `import()` site to
the set of strings it folded to, which is what the lowering switches on. A
`Dep::Wasm` or a `Dep::Builtin` in a folded set works for free.

One ordering rule has to be decided rather than inherited. A statically
imported module runs its body before the importer's; a dynamically imported one
runs its body at the first `import()` that reaches it, and node's order is
observable through a top-level side effect the way `tests/modules/reexport`
already tests. Folding every member into the static graph would run all of them
at startup, which diverges. The answer that keeps node's order is a
once-flag per module: a folded member that no static import reaches gets its
body behind a guard, and the switch arm runs it on first arrival. A member that
some static import already reaches is already ordered and the guard folds away.

**What it gives up.** A specifier genuinely computed at run time, from a file
read or an environment variable, does not fold and is a compile error. That is
a real loss against node and it is the same loss the project already takes
everywhere else. The error must name the expression and list the forms that
fold, because "cannot be resolved ahead of time" tells a reader nothing about
what to write instead.

**Rejected: a build-populated registry keyed on every statically-known
specifier in the program.** That is folding without the type, and it answers
the wrong question: a program with `import("./a.ts")` somewhere else does not
mean `import(k)` here may reach `./a.ts`. It makes the binary larger and the
error later, and it cannot say which site is at fault.

---

## 7. Node compatibility

What a program written against node gets from this graph today, and what the
design in sections 4 to 6 adds. Everything in the first list is exercised by
`examples/` or was run while writing this; everything in the second was run and
diverged.

**Works now.** Relative specifiers in every spelling, `./m`, `./m.ts` and
`./m.js` alike. `node_modules`, including scoped packages and subpaths. A
package's `exports`, `module` or `main`. The `node:` builtins that `crates/tsllvm/src/api/`
declares, under both `node:fs` and `fs`. Every export form, including
`export default`, `export { a as b } from` and `export *`. `import * as m`,
resolved at compile time so `m.parse(s)` is the direct call. `require("./m")`
and `await import("./m")` with a literal. `import.meta.url`, `.filename` and
`.dirname`. `.wasm` imports. Dependency-first evaluation, depth first in
specifier order, which is observable through a top-level side effect and is
what `tests/modules/reexport` pins.

**Does not work now.** Each of these was run against node 26.8.1 and node
produced an answer:

| a node program that | node | here | fixed by |
| --- | --- | --- | --- |
| imports `./m.js` beside an `m.d.ts` | runs | refused | section 4 |
| depends on a package with `main` and `types` | runs | refused | section 4 |
| imports a `.json` file | runs | refused | section 4 |
| imports `pkg/sub` through an `exports` `"./*"` pattern | runs | refused | section 5 |
| depends on a package whose `exports` orders its own conditions | runs | **silently picks a different file** | section 5 |
| has an import cycle | runs | refused | section 3, not yet designed |
| calls `import(expr)` with a computed specifier | runs | refused | section 6 |
| imports `node:cluster`, `node:vm`, `node:repl` | runs | refused by name | out of scope here |
| calls `WebAssembly.instantiate` on a buffer | runs | refused by name | `NEXT-WASM.md` section 7 |

Two more that node has no opinion about, both `tsc`'s: a `tsconfig.json`
`paths` alias does not resolve, and a `.d.ts` reached through
`/// <reference path>` is not followed.

### A branch the target cannot reach

A cross-runtime library ships one implementation per runtime and picks between
them at startup. Every check it picks with is a constant here, because the
target is known when the program is compiled, so the arms that cannot run are
not merely dead code: **their specifiers are never collected, so the files
behind them are never read, parsed or compiled.**

`unjs/std-env` is the library that names the forms, and reading it was worth
more than surveying for them: its checks are `"Bun" in globalThis` rather than
`typeof Bun`, which a survey of `typeof` would have missed entirely, and its
`isNode` is `!!process?.versions?.node`, which is the check the
`process.versions` work above repaired. What folds:

- `typeof X`, including through `globalThis.X`
- `"X" in globalThis`
- `globalThis.X` for its truthiness
- `process.versions.node`, with or without the optional chain
- `process.platform` and `process.arch` against a literal
- `&&`, `||`, `!`, a ternary, and an `if` / `else if` chain over any of those

`api::global_typeof` is the table behind them and its answers are node 26's
own, read from node rather than assumed. Two sets are deliberately absent:
`navigator` and `fetch`, which node has and this does not fully, so an answer
either way is a claim this compiler cannot keep; and `module`, `require`,
`__dirname` and `__filename`, whose answer turns on whether the file is a
module rather than on the runtime.

Measured across 2,981 files of real packages, the checks that actually appear
are `typeof globalThis` 64 times, `self` 52, `window` 49, `process` 47,
`document` 47, `global` 37, `process.versions` 29 and `process.platform` 21.
The browser globals dominate, and they are the ones that have to fold to
`undefined` for the node branch to be reached at all.

**The loader, the checker and the builder all ask `loader::fold_bool`.** That
is not tidiness. Eliding in the loader alone left the checker typing an import
whose module had never been loaded, and fixing that left the builder doing the
same; an arm that is dead for one of the three and alive for another is a
miscompile rather than an error.

`tests/modules/runtime` is the fixture. Four implementations, one of which
imports `bun:sqlite`, and two files loaded out of five.

### A program that reads its user's config

Worth its own answer, because it is the shape most command-line programs have
and the three questions in it have three different answers.

**A JSON config at a path known only at run time already works**, and it is not
a module-graph question at all. `JSON.parse(readFileSync(p, "utf8"))` answers
an `unknown`, `typeof`, `Array.isArray` and a `null` comparison narrow it, and
what comes out is a checked record. Built and run against node on a config the
compiler never saw, both print `acme 8080 true`, and a config with the wrong
type in it throws where the check is rather than corrupting a field. An `as`
across that boundary stays refused, which is the same rule the rest of the
compiler holds: an assertion is not a proof.

**A JSON config named by a literal should become a constant**, which is section
4, and is a different feature wearing a similar name. `import conf from
"./defaults.json"` is the program's own data and is known when it is compiled;
the user's file is not.

**A `.js` or `.ts` config written by the user cannot work, and no folding
reaches it.** The file does not exist when the compiler runs, so there is
nothing to compile and no type to fold. This is the one case that needs an
engine in the binary, and section 6 says what that would cost. Neither perry
nor porffor can do it either: perry's runtime fallback resolves node builtins
by string and rejects anything else with `ERR_MODULE_NOT_FOUND`, and porffor
has no module system at all. scriptc can, behind `--dynamic`. bun can, because
`bun --compile` ships JavaScriptCore.

The honest advice for a program being written against this compiler today:
**make the config data rather than code.** JSON, and a schema checked at the
boundary. That is a better design than an executable config for reasons that
have nothing to do with this compiler, and it is the only one that works here.

**What stays refused after all of it.** A specifier computed from something
the compiler cannot see, a module whose bytes arrive at run time, and an import
cycle with a top-level read across it. The first two are the standing trade
this compiler makes and the third is a program node itself throws a
`ReferenceError` for; saying so at compile time is the better answer, not a
worse one.

**The refusals must name the format, not the resolution.** `./conf.json` today
reports `cannot resolve`, which sends the reader to look for a missing file
that is right there. Whatever of section 4 lands first, that message goes with
it.


## 8. Prior art

Read from source, cloned to `~/Workspace/vendor/`.

- **oxc_resolver** `c442f17`. Section 5. `resolve` and `resolve_dts` as two
  algorithms over one path cache; tsconfig with `extends`, `paths` and
  `references`; `typesVersions`. Standalone of `oxc` proper.
- **esbuild**. `handleGlobPattern` and `GlobResolveAST` in
  `internal/js_parser/js_parser.go`, `__glob` in `internal/runtime/runtime.go`.
  Relative patterns only.
- **rolldown**. Uses `oxc_resolver`. `rolldown_plugin_vite_dynamic_import_vars`
  is the Vite algorithm with its constraints spelled out in
  `to_valid_glob`.
- **bun**. `src/standalone_graph/StandaloneModuleGraph.rs`: an embedded virtual
  filesystem under `/$bunfs/` in the compiled executable. Possible because
  JavaScriptCore ships with it.
- **perry**, `@perryts/perry` on npm, `github.com/PerryTS/perry`.
  `crates/perry-hir/src/dynamic_import.rs`, 1,779 lines, is the const-folding
  lattice section 6 recommends, cap and all.
- **porffor**, `github.com/CanadaHonk/porffor`. **It has no module system.**
  `compiler/codegen.js` tolerates an `ImportDeclaration` only when
  `importKind === 'type'` and otherwise answers `no generation for
  ImportDeclaration`. It is not prior art for this; it is a data point that a
  compiler can go a long way without one.
- **scriptc**, `github.com/vercel-labs/scriptc`. Real, a pnpm workspace with a
  Rust `native/` half. Not read in depth.
- **zig**. `@import(comptime target: []const u8) anytype`, from
  `doc/langref.html.in`. The operand must be comptime-known, which is the same
  refusal this compiler makes. **The transferable part is `.zon`**: a data file
  is imported and *becomes the literal value at compile time*, with the result
  type propagated into it. That is section 4's `.json` design, already shipped
  by somebody.

All three names the brief asked about resolve to real projects. `perry` on npm
is a different, unrelated twelve-year-old package; the one this repository's
benchmarks mean is `@perryts/perry`.

**Not read from source, and named as such.** Rust's crate-as-compilation-unit
and its query-and-fingerprint incremental model, Swift's binary module
interfaces, Go's package-per-directory with cycles rejected outright, and
OCaml's `.mli` interfaces with a topological order enforced by the build. The
one that bears on a decision here is Rust's, in the incrementality subsection
of section 3, and the argument made there does not depend on a detail: rustc's
analyses are per-crate and can be cached per-crate, and this compiler's are
per-program by design. Anyone proposing incrementality should read rustc's
query system properly first, because this document has not.

---

## 9. What was rejected, and what it cost

Nothing was recorded in this area before, so this is the start of the record.

| rejected | why it lost |
| --- | --- |
| `oxc_resolver` for speed | 0.5 ms on a 257-file graph against 33 new crates. Resolution is under 5 percent of a compile after section 2. |
| Hand-writing the `.d.ts` pairing and keeping our resolver | The three measured cases are cheap; the long tail behind them is not, and 193 lines of resolution already gets all three wrong. |
| A run-time module registry over everything reachable (bun's model) | Needs an engine to evaluate a module the compiler did not plan for. There is none, and the set is unbounded. |
| An interpreter for the dynamic case, *as part of this work* | Not a module-graph change: a second execution tier with its own boundary, values and ordering. Out of scope here, not out of scope for the project. scriptc ships one at about 620 KB, opt-in, so the old "nothing has asked" is retired. |
| A registry keyed on every literal specifier in the program | Folding without the type. Larger binary, later error, cannot name the site at fault. |
| Caching resolution across builds, mmap, parallel reads | Loading is 12.5 percent of a compile and reading is 7 percent of loading. There is no number here to chase. |
| Incrementality now | The analyses are whole-program by construction. See section 3. |
| An optional dependency compiled to a runtime `MODULE_NOT_FOUND` | Estimated at twenty lines, measured at ~150 across six files, and worth less than that: `require` is only typeable in `tsc` because it answers `any`, which this compiler does not have. |
| Reordering `conditions`'s fixed list to match node | The order belongs to each package's own `exports` object, not to this compiler. No list is right for two packages that disagree. |
| Following `/// <reference path>` | Worth doing eventually, worth nothing today: the node surface is `crates/tsllvm/src/api/` and no program here reaches a package that needs it. Noted so the next reader knows it was seen, not missed. |

---

## 10. The order to build it

0. **`oxc_resolver`. Done**, and out of order: it was step 2 and it closed the
   `exports` condition divergence, which outranked everything.
1. **`.json` as a compile-time constant, section 4. Done.** It was 46 of the 75
   diagnostics on a real dependency tree and is now none of them.
2. **Not the optional-dependency fix.** It was second here on a twenty-line
   estimate that the work disproved, and the honest replacement, resolving what
   a program can reach rather than what it mentions, is a design rather than a
   fix. See the section above. Skip to step 3.
3. **The declaration pair, section 4. Done.** `Dep::File(FileId)` did not have
   to change: the pairing sits on `Unit` as `types`, resolution answers twice,
   and `collect_fns` takes a JavaScript function's types from its declaration
   while the implementation supplies the arity and the code.
4. **Cycles whose cross-edges are all inside function bodies.** The analysis is
   available. Its frequency is the one thing here that is not measured: webpack
   stops before the sort runs, so nothing yet says how often a real tree needs
   it. Measure before building.
5. **Dynamic import folding, section 6.** 13 sites in that tree. The largest
   piece, and it wants the type checker, which is why it is last.

`tsconfig.json` arrives with step 2 and needs a decision that is not resolution:
which of `strict`, `target` and `noUncheckedIndexedAccess` this compiler reads
from it, given `--unchecked-index` is a flag here today. Do not let it in by
accident through the resolver.

---

## 11. How to know it worked

- `benchmarks/modules/run.sh` at `RUNS=7` on a quiet machine, and the `graph`
  columns against node. A module-graph change that does not move one of those
  has no reason.
- `TSLLVM_PHASES=1 tsllvm check <entry>` for the split and the candidate-path
  count. The probe count is the one that catches a resolution regression,
  because it is exact and does not need a quiet machine.
- The five programs in sections 4 and 7 belong in `tests/modules/` as
  fixtures the moment step 1 lands: the `.js` with a `.d.ts`, the package with
  `main` and `types`, the `exports` subpath pattern, the ordered `exports`
  conditions and the `.json` import. They are the reason the work is happening
  and no gate would notice any of them breaking again. The conditions one
  belongs in `just conformance` rather than `just conformance`, because what is wrong with
  it is that it answers, and only a comparison against node catches that.
- `just ready`, which is green here except for `just linux`. That one has been
  red since `aa7f983`: `runtime/tests/linux/run.sh` compiles the runtime with
  its own copy of the flag list and never had the `-DTSLLVM_VERSION` that
  `main.rs::version_define` supplies, so `runtime/sys.c` fails on an undeclared
  identifier. Nothing in this work touches it. It is the fourth copy of a list
  whose own comment in `main.rs` says one list rather than three.

## 12. What this branch changed

Three commits of code, all measured above, and the rest documentation.

- `5ff746b` the load split under `TSLLVM_PHASES`, the candidate-path counter,
  and `benchmarks/modules/`, because there was no multi-file sample to measure.
- `2c3094d` the candidate order in `as_file`. Load on a 1,025-file graph from
  24.2 ms to 13.4, resolution from 15.7 to 4.7, candidate paths from 27,522 to
  3,058.
- `91da09b` two metadata numberings that collided. `!900`, `!901` and `!902`
  were literals while an alias set took `n * 2 + 1` and `n * 2 + 2` from zero,
  so the 450th distinct alias set wrote `!900` a second time and LLVM refused
  the whole module with `Metadata id is already used`. A 513-file graph is the
  smallest size tested that fails and 257 passes; **no program in this
  repository was ever large enough to find it.** The four sizes from 257 to
  1,025 files now build and print what node prints.

`just conformance`, `just conformance`, `just reproducible`, `just rc`,
`just runtime`, `just verify`, `abi-check` and `just sanitize`
are green.
