# General AOT Support for Dynamic JavaScript Boundaries

This plan tracks the five general compiler mechanisms that let `ferrits` compile
real-world JavaScript/TypeScript npm packages (such as `eventemitter3`,
`earcut`, `colord`, `parse-svg-path`, and `pixi.js`) while preserving `ferrits`'s
core contract: closed-world AOT compilation, fixed C-struct layouts and unboxed
`i64`/`f64` math on statically typed code, Perceus RC, and zero embedded JS VM.

Every mechanism is pay-for-what-you-use: programs that do not use dynamic `any`
writes/calls, `open` classes, first-class constructor values, or ES5 prototype
classes pay 0 bytes and 0 instructions.

## Phases

### Phase 1 — Front-End Desugaring for ES5 Prototype Classes, CommonJS, and `hasOwnProperty`
- **`Object.prototype.hasOwnProperty`**: expose as a first-class callable backed
  by `Object.hasOwn`, supporting both `Object.prototype.hasOwnProperty.call(o, k)`
  and `const has = Object.prototype.hasOwnProperty; has.call(o, k)`.
- **CommonJS `module.exports` / `exports.<name>`**: in CommonJS `.js`/`.cjs`
  units (no ESM `import`/`export`), bind `module` / `exports` as CJS module
  export targets instead of `import("node:module")`, synthesizing default and
  named exports from `module.exports = X` and `exports.foo = Y`.
- **ES5 prototype classes (`infer/proto.rs`)**: extend `prototype_classes`
  beyond `F.prototype = P` to recognize `function F(...) { ... }` +
  `F.prototype.m = function(...) { ... }` + `F.prototype.alias = F.prototype.m`
  + `F.staticProp = v`, registering a normal `ClassInfo` unified with any
  paired `.d.ts` `declare class F`.

### Phase 2 — Opt-In `open` Classes (`class_rest_slot`)
- Extend `infer/keylog.rs`, `ClassInfo`, `build/open.rs`, and `emit.rs` so
  classes that receive dynamic property writes (`this[k] = v`, `obj[k] = v`, or
  writes through `any`) gain an opt-in `rest` overflow record slot (mirroring
  `Shape::open` / `shape_rest_slot`).
- Dynamic writes check declared fields/setters first (writing directly at fixed
  offsets when keys match) and store undeclared properties in `class_rest_slot`
  with full Perceus RC drop, `Object.keys`, `in`, `delete`, and `for...in`.

### Phase 3 — Closed-World `Ty::Any` Dynamic Protocol
- Mirror existing `described_member_read` (`build/member.rs`) with:
  - `described_member_write` (`any.prop = v`, `any[k] = v`) dispatching over
    `Analysis::described` (declared fields/setters, `Dict`, `Array`/`TypedArray`,
    and `open` `rest` slots).
  - `described_member_call` (`any.m(args)`, `any[k](args)`) dispatching over
    `Analysis::described` via existing `fn_adapter` thunks.
  - Dynamic arithmetic, bitwise, and comparison operators on `Ty::Any`
    (generalizing `Builder::dynamic_add`), while keeping `Ty::Unknown` strict.

### Phase 4 — First-Class Dynamic Constructor Values (`new ClassRef(...args)`)
- For any class whose constructor flows into a runtime value (e.g. plugin
  registries or `new PipeClass(this)`), emit a uniform constructor thunk
  `(args: unknown[]) => unknown` (mirroring `fn_adapter`) that validates/unboxes
  arguments, constructs the instance, and boxes it as `Ty::Described` (or the
  declared base class).

### Phase 5 — Standard JSDoc Type Reading & Variadic Heterogeneous Tuples
- Parse standard JSDoc `@typedef`, `@type`, `@param`, and `@returns` annotations
  in `.js`/`.mjs` files (matching `tsc --allowJs`) so pure-JS packages get
  exact static layouts instead of falling back to `any`.
- Support variadic heterogeneous tuples (`[T, ...U[]]`) in `TupleTy` /
  `decl.rs` / `element.rs` / `build/` with typed prefix and rest projections.
