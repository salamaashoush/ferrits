// Web Locks API (`navigator.locks`), matching Node 27's `LockManager` and `Lock`.

export type LockMode = "exclusive" | "shared";

export interface LockOptions {
  mode?: LockMode;
  ifAvailable?: boolean;
  steal?: boolean;
  signal?: AbortSignal;
}

export interface LockInfo {
  name: string;
  mode: LockMode;
  clientId: string;
}

export interface LockManagerSnapshot {
  held: LockInfo[];
  pending: LockInfo[];
}

export type LockGrantedCallback<T = unknown> = (lock: Lock | null) => T | Promise<T>;

export class Lock {
  readonly name: string;
  readonly mode: LockMode;

  constructor(name: string, mode: LockMode) {
    this.name = name;
    this.mode = mode;
  }

  get [Symbol.toStringTag](): string {
    return "Lock";
  }
}

interface HeldLock {
  readonly id: number;
  readonly name: string;
  readonly mode: LockMode;
  readonly clientId: string;
  onSteal: ((err: Error) => void) | null;
}

interface PendingLock {
  readonly name: string;
  readonly mode: LockMode;
  readonly clientId: string;
  readonly grant: (held: HeldLock) => void;
}

export class LockManager {
  private _held: HeldLock[] = [];
  private _pending: PendingLock[] = [];
  private _nextId = 1;
  private readonly _clientId = "ferrits-0";

  request<T>(name: string, callback: LockGrantedCallback<T>): Promise<T>;
  request<T>(name: string, options: LockOptions, callback: LockGrantedCallback<T>): Promise<T>;
  async request<T>(
    name: string,
    optionsOrCallback: LockOptions | LockGrantedCallback<T>,
    maybeCallback?: LockGrantedCallback<T>,
  ): Promise<T> {
    let options: LockOptions = {};
    let callback: LockGrantedCallback<T>;
    if (typeof optionsOrCallback === "function") {
      callback = optionsOrCallback;
    } else {
      options = optionsOrCallback ?? {};
      if (typeof maybeCallback !== "function") {
        throw new TypeError("Failed to execute 'request' on 'LockManager': callback must be a function.");
      }
      callback = maybeCallback;
    }

    const lockName = String(name);
    if (lockName.startsWith("-")) {
      throw new DOMException("Lock name may not start with hyphen", "NotSupportedError");
    }

    const mode: LockMode = options.mode ?? "exclusive";
    if (mode !== "exclusive" && mode !== "shared") {
      throw new TypeError(`mode '${String(mode)}' is not a valid enum value of type LockMode.`);
    }

    const ifAvailable = Boolean(options.ifAvailable);
    const steal = Boolean(options.steal);
    const signal = options.signal;

    if (steal && mode !== "exclusive") {
      throw new DOMException('mode: "shared" and steal are mutually exclusive', "NotSupportedError");
    }
    if (steal && ifAvailable) {
      throw new DOMException("ifAvailable and steal are mutually exclusive", "NotSupportedError");
    }
    if (signal !== undefined && (steal || ifAvailable)) {
      throw new DOMException("signal cannot be used with steal or ifAvailable", "NotSupportedError");
    }
    if (signal !== undefined && signal.aborted) {
      throw signal.reason ?? new DOMException("The lock request is aborted.", "AbortError");
    }

    if (steal) {
      const broken: HeldLock[] = [];
      const kept: HeldLock[] = [];
      for (let i = 0; i < this._held.length; i++) {
        const h = this._held[i]!;
        if (h.name === lockName) broken.push(h);
        else kept.push(h);
      }
      this._held = kept;
      for (let i = 0; i < broken.length; i++) {
        const cb = broken[i]!.onSteal;
        if (cb) cb(new DOMException("The operation was aborted", "AbortError"));
      }
      const held = this._acquireImmediate(lockName, mode);
      return await this._runWithHeld(held, callback);
    }

    if (ifAvailable) {
      if (this._hasPendingFor(lockName) || this._conflictsWithHeld(lockName, mode)) {
        return await callback(null);
      }
      const held = this._acquireImmediate(lockName, mode);
      return await this._runWithHeld(held, callback);
    }

    if (!this._hasPendingFor(lockName) && !this._conflictsWithHeld(lockName, mode)) {
      const held = this._acquireImmediate(lockName, mode);
      return await this._runWithHeld(held, callback);
    }

    const held = await new Promise<HeldLock>((resolve, reject) => {
      let settled = false;
      const entry: PendingLock = {
        name: lockName,
        mode,
        clientId: this._clientId,
        grant: (h: HeldLock) => {
          if (settled) return;
          settled = true;
          if (signal !== undefined) {
            signal.removeEventListener("abort", onAbort);
          }
          resolve(h);
        },
      };
      const onAbort = (): void => {
        if (settled) return;
        settled = true;
        const idx = this._pending.indexOf(entry);
        if (idx !== -1) {
          this._pending.splice(idx, 1);
        }
        this._drainPending();
        reject(signal?.reason ?? new DOMException("The lock request is aborted.", "AbortError"));
      };
      if (signal !== undefined) {
        signal.addEventListener("abort", onAbort);
      }
      this._pending.push(entry);
    });

    return await this._runWithHeld(held, callback);
  }

  async query(): Promise<LockManagerSnapshot> {
    const held: LockInfo[] = [];
    for (let i = 0; i < this._held.length; i++) {
      const h = this._held[i]!;
      held.push({ name: h.name, mode: h.mode, clientId: h.clientId });
    }
    const pending: LockInfo[] = [];
    for (let i = 0; i < this._pending.length; i++) {
      const p = this._pending[i]!;
      pending.push({ name: p.name, mode: p.mode, clientId: p.clientId });
    }
    return { held, pending };
  }

  private _hasPendingFor(name: string): boolean {
    for (let i = 0; i < this._pending.length; i++) {
      if (this._pending[i]!.name === name) return true;
    }
    return false;
  }

  private _conflictsWithHeld(name: string, mode: LockMode): boolean {
    for (let i = 0; i < this._held.length; i++) {
      const h = this._held[i]!;
      if (h.name !== name) continue;
      if (mode === "exclusive" || h.mode === "exclusive") return true;
    }
    return false;
  }

  private _acquireImmediate(name: string, mode: LockMode): HeldLock {
    const held: HeldLock = {
      id: this._nextId++,
      name,
      mode,
      clientId: this._clientId,
      onSteal: null,
    };
    this._held.push(held);
    return held;
  }

  private async _runWithHeld<T>(
    held: HeldLock,
    callback: LockGrantedCallback<T>,
  ): Promise<T> {
    const self = this;
    const lock = new Lock(held.name, held.mode);
    let resolveWait!: () => void;
    let rejectWait!: (err: Error) => void;
    const wait = new Promise<void>((resolve, reject) => {
      resolveWait = resolve;
      rejectWait = reject;
    });
    const resP = (async () => {
      try {
        return await callback(lock);
      } finally {
        held.onSteal = null;
        const idx = self._held.indexOf(held);
        if (idx !== -1) {
          self._held.splice(idx, 1);
        }
        self._drainPending();
        resolveWait();
      }
    })();
    held.onSteal = (err: Error) => {
      held.onSteal = null;
      resP.catch(() => {});
      rejectWait(err);
    };
    await wait;
    return await resP;
  }

  private _drainPending(): void {
    const blocked = new Set<string>();
    const granted: Array<[PendingLock, HeldLock]> = [];
    const remaining: PendingLock[] = [];
    for (let i = 0; i < this._pending.length; i++) {
      const req = this._pending[i]!;
      if (blocked.has(req.name) || this._conflictsWithHeld(req.name, req.mode)) {
        blocked.add(req.name);
        remaining.push(req);
      } else {
        const held = this._acquireImmediate(req.name, req.mode);
        granted.push([req, held]);
      }
    }
    this._pending = remaining;
    for (let i = 0; i < granted.length; i++) {
      const pair = granted[i]!;
      pair[0].grant(pair[1]);
    }
  }

  get [Symbol.toStringTag](): string {
    return "LockManager";
  }
}

export const locks = new LockManager();
