export declare enum Usage {
  READ = 1,
  WRITE = 2,
  BOTH = 3,
}

export declare enum Mode {
  FAST = "fast",
  SAFE = "safe",
}

export type Blend = "normal" | "add" | "multiply" | "darken" | "screen";
export declare function lookupMode(m: Blend): number;

export declare class Holder {
  label: string;
  ref: { v: number };
  constructor(label: string);
  hasRef(): boolean;
  destroy(): void;
}
