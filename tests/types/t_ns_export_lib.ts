// The declaring half of `t_ns_export.ts`.
export declare namespace Repeat {
  export interface Options<A> {
    readonly times?: number;
    readonly seed?: A;
  }
  export type Kind = "one" | "two";
  export namespace Inner {
    export type Deep = number;
  }
}

export const zero = 0;
