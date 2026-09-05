// What a package that patches a prototype ships beside its code: the
// `declare global` here and the assignment in `shim.js` are one member, paired
// across the graph rather than within a file. `@types/x` declaring what `x`
// implements is the same split one package further apart, and works the same
// way.
declare global {
  interface Array<T> {
    first(): T | undefined;
  }
  var shimLoaded: boolean;
}

export declare const version: string;
