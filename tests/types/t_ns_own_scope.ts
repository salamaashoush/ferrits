// A bare name inside a namespace is that namespace's member first. The rewrite
// that answered one held only the names exactly one namespace declares, so two
// namespaces each with a `Proto` put nothing there and `interface One extends
// Proto` was refused as not an interface in this file. Effect's `DateTime`
// declares a `Proto` and the `TimeZone` beside it declares another.
export declare namespace Alpha {
  export interface Proto {
    readonly kind: string;
  }
  export interface One extends Proto {
    readonly n: number;
  }
}

export declare namespace Beta {
  export interface Proto {
    readonly tag: string;
  }
  export interface Two extends Proto {
    readonly s: string;
  }
  export type Read = (p: Proto) => string;
}

const a: Alpha.One = { kind: "a", n: 1 };
const b: Beta.Two = { tag: "b", s: "x" };
const read: Beta.Read = (p) => p.tag;
const proto: Beta.Proto = { tag: "p" };

console.log(a.kind, a.n, b.tag, b.s, read(proto));
