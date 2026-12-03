export type Ctor<T> = new () => T;
export interface BoxOpts<T> {
  onItem?: (item: T) => void;
}
export declare class Item {
  label: string;
}
export declare class BaseNode {
  tag: string;
  constructor(tag: string);
}
export declare class LeafA extends BaseNode {
  aVal: number;
  constructor(v: number);
}
export declare class LeafB extends BaseNode {
  bVal: string;
  constructor(v: string);
}
export declare function makeFromCtor<T>(C: Ctor<T>): T;
export declare function inferFromCallback<T>(opts: BoxOpts<T>, val: T): T;
export declare function convertArrays(items: Record<string, any>[]): number;
export declare function describeLeaf(leaf: LeafA | LeafB): string;
export declare function downcastHelper(node: BaseNode): string;
export declare function compoundOptMul(base: number[], factor?: number): number;
export declare function unionRecordRead(rec: Record<string, number>, key: string | number): number;
export declare function restAndSpreadUnknown(opts: unknown, extra: unknown): string;
export declare function cjsDefaultInterop(fn: (x: number) => number): number;
