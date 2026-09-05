export declare function add(a: number, b: number): number;
export declare function greet(who: string): string;
export declare const VERSION: string;
export declare class Counter {
  count: number;
  constructor(start: number);
  bump(by: number): number;
  get doubled(): number;
}
export declare function pair<T>(a: T, b: T): T[];
export interface Small {
  a: number;
}
export declare function readA(s: Small): number;
