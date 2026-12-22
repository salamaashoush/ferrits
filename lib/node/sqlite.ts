// `node:sqlite` overlay over `ferrits:internal/sqlite`.
// Implements Node 27's `DatabaseSync.prototype.createTagStore` and `SQLTagStore`
// as an LRU-cached tagged-template query runner in pure TypeScript.

export type SQLInputValue = null | number | bigint | string | Uint8Array;
export type SQLOutputValue = null | number | bigint | string | Uint8Array;
export type SQLRunResult = { changes: number; lastInsertRowid: number };

interface StmtCache<S> {
  getStmt(strings: readonly string[]): S;
  size(): number;
  clear(): void;
}

function createStmtCache<S>(prepare: (sql: string) => S, maxSize: number): StmtCache<S> {
  const cache = new Map<string, S>();
  const order: string[] = [];
  return {
    getStmt(strings: readonly string[]): S {
      let sql = strings.length > 0 ? strings[0]! : "";
      for (let i = 1; i < strings.length; i++) {
        sql += "?" + strings[i]!;
      }
      const hit = cache.get(sql);
      if (hit !== undefined) {
        const idx = order.indexOf(sql);
        if (idx >= 0) {
          order.splice(idx, 1);
          order.push(sql);
        }
        return hit;
      }
      const stmt = prepare(sql);
      if (maxSize > 0) {
        if (order.length >= maxSize) {
          const oldest = order.shift();
          if (oldest !== undefined) {
            cache.delete(oldest);
          }
        }
        cache.set(sql, stmt);
        order.push(sql);
      }
      return stmt;
    },
    size(): number {
      return order.length;
    },
    clear(): void {
      cache.clear();
      order.length = 0;
    },
  };
}

export class SQLTagStore {
  readonly #db: unknown;
  readonly #capacity: number;
  readonly #sizeFn: () => number;
  readonly #clearFn: () => void;
  readonly #getFn: (
    strings: readonly string[],
    values: SQLInputValue[],
  ) => Record<string, SQLOutputValue> | undefined;
  readonly #allFn: (
    strings: readonly string[],
    values: SQLInputValue[],
  ) => Record<string, SQLOutputValue>[];
  readonly #runFn: (
    strings: readonly string[],
    values: SQLInputValue[],
  ) => SQLRunResult;
  readonly #iterateFn: (
    strings: readonly string[],
    values: SQLInputValue[],
  ) => IterableIterator<Record<string, SQLOutputValue>>;

  constructor(
    db: unknown,
    capacity: number,
    sizeFn: () => number,
    clearFn: () => void,
    getFn: (
      strings: readonly string[],
      values: SQLInputValue[],
    ) => Record<string, SQLOutputValue> | undefined,
    allFn: (
      strings: readonly string[],
      values: SQLInputValue[],
    ) => Record<string, SQLOutputValue>[],
    runFn: (
      strings: readonly string[],
      values: SQLInputValue[],
    ) => SQLRunResult,
    iterateFn: (
      strings: readonly string[],
      values: SQLInputValue[],
    ) => IterableIterator<Record<string, SQLOutputValue>>,
  ) {
    this.#db = db;
    this.#capacity = capacity;
    this.#sizeFn = sizeFn;
    this.#clearFn = clearFn;
    this.#getFn = getFn;
    this.#allFn = allFn;
    this.#runFn = runFn;
    this.#iterateFn = iterateFn;
  }

  get db(): unknown {
    return this.#db;
  }

  get capacity(): number {
    return this.#capacity;
  }

  get size(): number {
    return this.#sizeFn();
  }

  clear(): void {
    this.#clearFn();
  }

  get(
    strings: readonly string[],
    ...values: SQLInputValue[]
  ): Record<string, SQLOutputValue> | undefined {
    return this.#getFn(strings, values);
  }

  all(
    strings: readonly string[],
    ...values: SQLInputValue[]
  ): Record<string, SQLOutputValue>[] {
    return this.#allFn(strings, values);
  }

  run(
    strings: readonly string[],
    ...values: SQLInputValue[]
  ): SQLRunResult {
    return this.#runFn(strings, values);
  }

  iterate(
    strings: readonly string[],
    ...values: SQLInputValue[]
  ): IterableIterator<Record<string, SQLOutputValue>> {
    return this.#iterateFn(strings, values);
  }
}

declare global {
  interface DatabaseSync {
    createTagStore(maxSize?: number): SQLTagStore;
  }
}

DatabaseSync.prototype.createTagStore = function (maxSize = 1000): SQLTagStore {
  if (!Number.isInteger(maxSize) || maxSize < 0) {
    throw new RangeError("The value of \"maxSize\" is out of range. It must be an integer >= 0");
  }
  const db = this;
  const store = createStmtCache((sql: string) => db.prepare(sql), maxSize);
  return new SQLTagStore(
    db,
    maxSize,
    () => store.size(),
    () => {
      store.clear();
    },
    (strings, values) => {
      const row = store.getStmt(strings).get(...values);
      if (row === undefined) return undefined;
      const copy: Record<string, SQLOutputValue> = {};
      for (const k of Object.keys(row)) {
        copy[k] = row[k]!;
      }
      return copy;
    },
    (strings, values) => {
      const out: Record<string, SQLOutputValue>[] = [];
      for (const row of store.getStmt(strings).all(...values)) {
        const copy: Record<string, SQLOutputValue> = {};
        for (const k of Object.keys(row)) {
          copy[k] = row[k]!;
        }
        out.push(copy);
      }
      return out;
    },
    (strings, values) => store.getStmt(strings).run(...values),
    (strings, values) => {
      const stmt = store.getStmt(strings);
      function* walk(): Generator<Record<string, SQLOutputValue>> {
        for (const row of stmt.iterate(...values)) {
          const copy: Record<string, SQLOutputValue> = {};
          for (const k of Object.keys(row)) {
            copy[k] = row[k]!;
          }
          yield copy;
        }
      }
      return walk();
    },
  );
};
