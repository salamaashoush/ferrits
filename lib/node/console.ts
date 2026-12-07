// `node:console` overlay: adds inspector no-ops (`profile`, `profileEnd`, `timeStamp`)
// and Node 22+ `createTask` / `context` beside the native console table.

export function profile(_label?: string): void {}

export function profileEnd(_label?: string): void {}

export function timeStamp(_label?: string): void {}

export interface ConsoleTask {
  run<T>(f: () => T): T;
}

export function createTask(_name: string): ConsoleTask {
  return {
    run<T>(f: () => T): T {
      return f();
    },
  };
}

export function context(): typeof console {
  return console;
}
