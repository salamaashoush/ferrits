/* What `addon.c` exports, in the shape napi-rs generates for a real package.
   This file is the only description of an addon's surface there is, and it is
   what ferrits compiles the call sites against. */
export declare function add(a: number, b: number): number
export declare function shout(s: string): string
export declare function isEven(n: number): boolean
export declare function note(s: string): void
export declare function boom(): number

export interface Box { width: number; height: number; label: string }
export interface Described { area: number; summary: string; square: boolean }
export declare function describe(b: Box): Described

export declare class Rect {
  constructor(w: number, h: number)
  get area(): number
  get label(): string
  get edges(): Array<string>
  scaled(k: number): number
  nameOf(prefix: string): string
}

export declare function words(s: string): Array<string>
export declare function total(ns: Array<number>): number

export declare function soon(n: number): Promise<number>
export declare function greet(who: string): Promise<string>
export declare function sized(n: number): Promise<Described>
export declare function nope(): Promise<string>
export declare function slowly(n: number): Promise<number>
export declare function twice(n: number, f: (x: number) => number): number
export declare function tag(s: string, f: (x: string) => string): string
export declare function nextDay(d: Date): Date
export declare function bump(n: bigint): bigint
export declare function digits(n: bigint): number
export declare function sizes(names: Record<string, string>): Record<string, number>
export declare class Slot {}
export declare function holdOn(v: number): Slot
export declare function readBack(s: Slot): number
export declare function sizeOf(x: string | Buffer): number
export declare function either(flag: boolean): string | number
