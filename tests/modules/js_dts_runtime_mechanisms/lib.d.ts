export interface ItemShape {
  readonly kind: string;
  value: number;
}

export declare class AlphaItem implements ItemShape {
  readonly kind = "alpha";
  value: number;
  constructor(v: number);
}

export declare class BetaItem implements ItemShape {
  readonly kind = "beta";
  value: number;
  extra: number;
  constructor(v: number, extra: number);
}

export type AnyItem = AlphaItem | BetaItem;

export interface Handler<T extends ItemShape = ItemShape> {
  name: string;
  run(item: T, out: number[]): boolean;
}

export declare const alphaBetaHandler: {
  name: string;
  run(item: AnyItem, out: number[]): boolean;
};

export declare const handlers: Record<string, Handler>;
export declare function registerHandler(key: string, handler: any): void;

export declare class Widget {
  label: string;
  child: ItemShape;
  flag: boolean | null;
  constructor(label: string);
  describe(): string;
  mixinTag(prefix: string): string;
}

export declare class SubWidget extends Widget {
  child: BetaItem;
  constructor(label: string);
}

export declare function runWithOptionalCalls(items: any[]): string;
export declare function toRgbaTuple(src: number[] | Float32Array): [number, number, number, number];
export declare function readUninitializedAny(set: boolean): string;
export declare function clearWidgetChild(w: any): string;
export declare function checkNullableBool(w: Widget): boolean;
export declare function dispatchHandler(item: ItemShape, out: number[]): boolean;
export declare function replaceTemplate(input: any): string;
export declare function chainedAsync(target: any): Promise<number>;
