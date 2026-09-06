export interface Derived extends Base { next: Derived | undefined; }
export interface Base { (n: number): number; }
export interface Bottom<T, Rebuild> { new(_: never): {}; readonly Rebuild: Rebuild; readonly Type: T; }
export interface Text extends Bottom<string, Text> {}
