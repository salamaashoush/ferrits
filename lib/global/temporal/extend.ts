// The five members of `Temporal` that live on somebody else's surface.
//
// `Date.prototype.toTemporalInstant` answers a `Temporal.Instant`, and the
// four `Stats` instants answer one too. A row in `crates/ferrits/src/api/date.rs` or
// `crates/ferrits/src/api/stats.rs` cannot say that: a class in a `lib/` module is an
// ordinary program class with no `ty::BUILTINS` row and no `t!` arm, so the
// table has no way to spell the type. TypeScript does, and
// `crates/ferrits/src/infer/extend.rs` is already the mechanism for a member declared and
// defined in a program over a surface this compiler laid out. So both halves
// are here and neither table names them.
//
// What the tables still owe this file is the numbers. `getTime` is
// milliseconds and that is exactly what node's `toTemporalInstant` reads; a
// `Stats` needs nanoseconds, because a `*Ms` double is short about 400 of them
// for any date since 1970, and `atimeNs` and its three siblings are the rows
// that carry them.
//
// The loader is the other half. A program writing
// `new Date(0).toTemporalInstant()` never writes `Temporal`, so the
// unresolved-reference scan that pulls this module in finds no reason to:
// `GLOBAL_LIBRARY_MEMBERS` in `crates/ferrits/src/api/mod.rs` is the list of member names
// that carry it too.
import { Instant } from "./instant.ts";

declare global {
  interface Date {
    toTemporalInstant(): Instant;
  }
  interface Stats {
    atimeInstant: Instant;
    mtimeInstant: Instant;
    ctimeInstant: Instant;
    birthtimeInstant: Instant;
  }
  interface BigIntStats {
    atimeInstant: Instant;
    mtimeInstant: Instant;
    ctimeInstant: Instant;
    birthtimeInstant: Instant;
  }
}

// The count straight rather than `Instant.fromEpochMilliseconds`, which is
// what node does and is observable: that member refuses a non-integer by name
// and this one lets `BigInt` refuse it, so an invalid `Date` here says the
// number cannot be converted rather than that an integer was expected.
Date.prototype.toTemporalInstant = function () {
  return new Instant(BigInt(this.getTime()) * 1000000n);
};

Object.defineProperty(Stats.prototype, "atimeInstant", {
  get() {
    return new Instant(this.atimeNs);
  },
});

Object.defineProperty(Stats.prototype, "mtimeInstant", {
  get() {
    return new Instant(this.mtimeNs);
  },
});

Object.defineProperty(Stats.prototype, "ctimeInstant", {
  get() {
    return new Instant(this.ctimeNs);
  },
});

Object.defineProperty(Stats.prototype, "birthtimeInstant", {
  get() {
    return new Instant(this.birthtimeNs);
  },
});

// The same four on what `stat` answers under `bigint: true`, which is a
// second class in node and so a second surface here.
Object.defineProperty(BigIntStats.prototype, "atimeInstant", {
  get() {
    return new Instant(this.atimeNs);
  },
});

Object.defineProperty(BigIntStats.prototype, "mtimeInstant", {
  get() {
    return new Instant(this.mtimeNs);
  },
});

Object.defineProperty(BigIntStats.prototype, "ctimeInstant", {
  get() {
    return new Instant(this.ctimeNs);
  },
});

Object.defineProperty(BigIntStats.prototype, "birthtimeInstant", {
  get() {
    return new Instant(this.birthtimeNs);
  },
});
