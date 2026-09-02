// `namespace` as a type scope, which is how half of DefinitelyTyped and every
// declaration that predates ES modules is written.
//
// A namespace is a prefix and nothing else here: `N.I` is one name, and a dot
// is a character no identifier has, so the tables a bare name is looked up in
// are the ones that answer a qualified one. Nesting composes.
//
// Inside its own namespace a member is written unqualified, and resolution
// here is lazy and out of context, so the scope cannot travel with the body.
// The rewrite is by name instead, and only where one namespace declares it: two
// that both do put nothing there, and the reference is refused rather than
// answered with whichever was read first.

declare namespace cfg {
  export interface Opts {
    depth: number;
    label: string;
  }
  export type Name = string;
  // Unqualified, which is what its own scope means.
  export type Pair = { opts: Opts; name: Name };

  export namespace deep {
    export interface Inner {
      n: number;
    }
  }
}

const o: cfg.Opts = { depth: 2, label: "x" };
const p: cfg.Pair = { opts: o, name: "n" };
const i: cfg.deep.Inner = { n: 7 };

function describe(c: cfg.Opts, n: cfg.Name): string {
  return n + ":" + c.depth + ":" + c.label;
}

console.log(describe(o, p.name), i.n);
