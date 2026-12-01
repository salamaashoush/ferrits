// ES2027 Explicit Resource Management: `DisposableStack` and `AsyncDisposableStack`.

export interface Disposable {
  [Symbol.dispose](): void;
}

export interface AsyncDisposable {
  [Symbol.asyncDispose](): Promise<void> | void;
}

export class DisposableStack {
  #disposed = false;
  #stack: Array<() => void> = [];

  get disposed(): boolean {
    return this.#disposed;
  }

  get [Symbol.toStringTag](): string {
    return "DisposableStack";
  }

  use<T extends Disposable | null | undefined>(value: T): T {
    if (this.#disposed) {
      throw new ReferenceError("Cannot add values to a disposed DisposableStack");
    }
    if (value !== null && value !== undefined) {
      const resource = value;
      this.#stack.push(() => {
        resource[Symbol.dispose]();
      });
    }
    return value;
  }

  adopt<T>(value: T, onDispose: (value: T) => void): T {
    if (this.#disposed) {
      throw new ReferenceError("Cannot add values to a disposed DisposableStack");
    }
    this.#stack.push(() => {
      onDispose(value);
    });
    return value;
  }

  defer(onDispose: () => void): void {
    if (this.#disposed) {
      throw new ReferenceError("Cannot add values to a disposed DisposableStack");
    }
    this.#stack.push(onDispose);
  }

  move(): DisposableStack {
    if (this.#disposed) {
      throw new ReferenceError("Cannot move elements from a disposed DisposableStack");
    }
    const next = new DisposableStack();
    next.#stack = this.#stack;
    this.#stack = [];
    this.#disposed = true;
    return next;
  }

  dispose(): void {
    if (this.#disposed) return;
    this.#disposed = true;
    const stack = this.#stack;
    this.#stack = [];
    let hasError = false;
    let error: unknown = undefined;
    for (let i = stack.length - 1; i >= 0; i--) {
      const fn = stack[i]!;
      try {
        fn();
      } catch (err) {
        if (hasError) {
          error = new SuppressedError(err, error, "An error was suppressed during disposal.");
        } else {
          hasError = true;
          error = err;
        }
      }
    }
    if (hasError) {
      throw error;
    }
  }

  [Symbol.dispose](): void {
    this.dispose();
  }
}

export class AsyncDisposableStack {
  #disposed = false;
  #stack: Array<() => Promise<void> | void> = [];

  get disposed(): boolean {
    return this.#disposed;
  }

  get [Symbol.toStringTag](): string {
    return "AsyncDisposableStack";
  }

  use<T extends AsyncDisposable | null | undefined>(value: T): T {
    if (this.#disposed) {
      throw new ReferenceError("Cannot add values to a disposed AsyncDisposableStack");
    }
    if (value !== null && value !== undefined) {
      const resource = value;
      this.#stack.push(() => resource[Symbol.asyncDispose]());
    }
    return value;
  }

  adopt<T>(value: T, onDisposeAsync: (value: T) => Promise<void> | void): T {
    if (this.#disposed) {
      throw new ReferenceError("Cannot add values to a disposed AsyncDisposableStack");
    }
    this.#stack.push(() => onDisposeAsync(value));
    return value;
  }

  defer(onDisposeAsync: () => Promise<void> | void): void {
    if (this.#disposed) {
      throw new ReferenceError("Cannot add values to a disposed AsyncDisposableStack");
    }
    this.#stack.push(onDisposeAsync);
  }

  move(): AsyncDisposableStack {
    if (this.#disposed) {
      throw new ReferenceError("Cannot move elements from a disposed AsyncDisposableStack");
    }
    const next = new AsyncDisposableStack();
    next.#stack = this.#stack;
    this.#stack = [];
    this.#disposed = true;
    return next;
  }

  async disposeAsync(): Promise<void> {
    if (this.#disposed) return;
    this.#disposed = true;
    const stack = this.#stack;
    this.#stack = [];
    let hasError = false;
    let error: unknown = undefined;
    for (let i = stack.length - 1; i >= 0; i--) {
      const fn = stack[i]!;
      try {
        await fn();
      } catch (err) {
        if (hasError) {
          error = new SuppressedError(err, error, "An error was suppressed during disposal.");
        } else {
          hasError = true;
          error = err;
        }
      }
    }
    if (hasError) {
      throw error;
    }
  }

  [Symbol.asyncDispose](): Promise<void> {
    return this.disposeAsync();
  }
}
