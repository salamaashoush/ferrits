export interface Readable { read(): string; }
export function make<T extends string>(value: T) {
  return class { read(): string { return value; } };
}
export const alias: (value: string) => new () => Readable = make as any;
