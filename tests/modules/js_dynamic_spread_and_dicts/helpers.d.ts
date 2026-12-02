export declare function runMath(x: number, y: number): number;
export declare function cacheSet(k: string, v: string): void;
export declare function cacheClear(k: string): void;
export declare function cacheGet(k: string): string;

export type Desc =
  | { flags?: number; groups: string }
  | { flags?: number; resources: string };

export declare function extractDesc(desc: Desc): string;

export declare class Dispatcher {
  log: string[];
  constructor();
  add(a: number, b: number, c?: number): void;
  join(prefix: string, ...rest: number[]): void;
  run(action: "add" | "join", data: any[]): void;
}
