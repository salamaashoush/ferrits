export interface Sized {
  readonly width: number;
}

export declare namespace Sizes {
  export interface Small {
    readonly width: number;
  }
  export namespace Wide {
    export interface Big {
      readonly width: number;
      readonly depth: number;
    }
  }
}

export function widthOf(s: Sizes.Small): number {
  return s.width;
}
