// `node:readline/promises` overlay: adds the `Readline` batched cursor helper class
// beside `createInterface` and `Interface`.

import * as internal from "ferrits:internal/readline/promises";

interface ReadlineAction {
  kind: "clearLine" | "clearScreenDown" | "cursorTo" | "moveCursor";
  a: number;
  b: number;
  hasB: boolean;
}

export class Readline {
  private readonly _stream: typeof process.stdout;
  private readonly _autoCommit: boolean;
  private _actions: ReadlineAction[] = [];

  constructor(stream: typeof process.stdout, options?: { autoCommit?: boolean }) {
    this._stream = stream;
    this._autoCommit = options?.autoCommit === true;
  }

  private _exec(act: ReadlineAction): void {
    if (act.kind === "clearLine") {
      internal.clearLine(this._stream, act.a);
    } else if (act.kind === "clearScreenDown") {
      internal.clearScreenDown(this._stream);
    } else if (act.kind === "cursorTo") {
      if (act.hasB) internal.cursorTo(this._stream, act.a, act.b);
      else internal.cursorTo(this._stream, act.a);
    } else {
      internal.moveCursor(this._stream, act.a, act.b);
    }
  }

  private _push(act: ReadlineAction): this {
    if (this._autoCommit) {
      this._exec(act);
    } else {
      this._actions.push(act);
    }
    return this;
  }

  clearLine(dir: -1 | 0 | 1): this {
    return this._push({ kind: "clearLine", a: dir, b: 0, hasB: false });
  }

  clearScreenDown(): this {
    return this._push({ kind: "clearScreenDown", a: 0, b: 0, hasB: false });
  }

  cursorTo(x: number, y?: number): this {
    return this._push({ kind: "cursorTo", a: x, b: y ?? 0, hasB: y !== undefined });
  }

  moveCursor(dx: number, dy: number): this {
    return this._push({ kind: "moveCursor", a: dx, b: dy, hasB: true });
  }

  rollback(): this {
    this._actions.length = 0;
    return this;
  }

  async commit(): Promise<void> {
    const pending = this._actions;
    this._actions = [];
    for (const act of pending) {
      this._exec(act);
    }
  }
}
