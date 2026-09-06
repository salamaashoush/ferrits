export interface Readable { read(): string; }
export const Constructor: new () => Readable = (function() {
  const label = "imported-iife";
  class Base { read(): string { return label; } }
  return Base as any;
})();

type T = string;
export const ScopedConstructor = (() => class { value: T = "module"; })();
