// Web platform globals:
// - Streams Standard queuing strategies: ByteLengthQueuingStrategy, CountQueuingStrategy
// - Web Storage API: Storage, localStorage, sessionStorage
// - QuotaExceededError
// - Performance global classes (shared with `node:perf_hooks`)

export interface QueuingStrategyInit {
  highWaterMark: number;
}

export class ByteLengthQueuingStrategy {
  readonly highWaterMark: number;

  constructor(init: QueuingStrategyInit) {
    if (!init || typeof init !== "object") {
      throw new TypeError("Failed to construct 'ByteLengthQueuingStrategy': parameter 1 is not of type 'object'.");
    }
    if (init.highWaterMark === undefined) {
      throw new TypeError("Failed to construct 'ByteLengthQueuingStrategy': Failed to read the 'highWaterMark' property from 'QueuingStrategyInit': Required member is undefined.");
    }
    this.highWaterMark = Number(init.highWaterMark);
  }

  size(chunk: { byteLength: number }): number {
    return chunk.byteLength;
  }

  get [Symbol.toStringTag](): string {
    return "ByteLengthQueuingStrategy";
  }
}

export class CountQueuingStrategy {
  readonly highWaterMark: number;

  constructor(init: QueuingStrategyInit) {
    if (!init || typeof init !== "object") {
      throw new TypeError("Failed to construct 'CountQueuingStrategy': parameter 1 is not of type 'object'.");
    }
    if (init.highWaterMark === undefined) {
      throw new TypeError("Failed to construct 'CountQueuingStrategy': Failed to read the 'highWaterMark' property from 'QueuingStrategyInit': Required member is undefined.");
    }
    this.highWaterMark = Number(init.highWaterMark);
  }

  size(_chunk?: unknown): number {
    return 1;
  }

  get [Symbol.toStringTag](): string {
    return "CountQueuingStrategy";
  }
}

export class Storage {
  private _map = new Map<string, string>();

  get length(): number {
    return this._map.size;
  }

  key(index: number): string | null {
    const idx = index >>> 0;
    let i = 0;
    for (const k of this._map.keys()) {
      if (i === idx) return k;
      i++;
    }
    return null;
  }

  getItem(key: string): string | null {
    const k = String(key);
    const v = this._map.get(k);
    return v === undefined ? null : v;
  }

  setItem(key: string, value: string): void {
    this._map.set(String(key), String(value));
  }

  removeItem(key: string): void {
    this._map.delete(String(key));
  }

  clear(): void {
    this._map.clear();
  }

  get [Symbol.toStringTag](): string {
    return "Storage";
  }
}

export const localStorage = new Storage();
export const sessionStorage = new Storage();

export class QuotaExceededError extends Error {
  readonly quota: number | null;
  readonly requested: number | null;

  constructor(message = "", options?: { quota?: number | null; requested?: number | null }) {
    super(message);
    this.name = "QuotaExceededError";
    this.quota = options?.quota ?? null;
    this.requested = options?.requested ?? null;
  }

  get [Symbol.toStringTag](): string {
    return "QuotaExceededError";
  }
}

export class PerformanceEntry {
  readonly name: string;
  readonly entryType: string;
  readonly startTime: number;
  readonly duration: number;
  readonly detail: unknown;

  constructor(name: string, entryType: string, startTime: number, duration: number, detail?: unknown) {
    this.name = name;
    this.entryType = entryType;
    this.startTime = startTime;
    this.duration = duration;
    this.detail = detail;
  }

  toJSON(): Record<string, unknown> {
    return {
      name: this.name,
      entryType: this.entryType,
      startTime: this.startTime,
      duration: this.duration,
    };
  }

  get [Symbol.toStringTag](): string {
    return "PerformanceEntry";
  }
}

export class PerformanceMark extends PerformanceEntry {
  constructor(name: string, options?: { startTime?: number; detail?: unknown }) {
    super(name, "mark", options?.startTime ?? performance.now(), 0, options?.detail);
  }

  override get [Symbol.toStringTag](): string {
    return "PerformanceMark";
  }
}

export class PerformanceMeasure extends PerformanceEntry {
  constructor(name: string, startTime: number, duration: number, detail?: unknown) {
    super(name, "measure", startTime, duration, detail);
  }

  override get [Symbol.toStringTag](): string {
    return "PerformanceMeasure";
  }
}

export class PerformanceResourceTiming extends PerformanceEntry {
  readonly initiatorType: string = "";
  readonly deliveryType: string = "";
  readonly nextHopProtocol: string = "";
  readonly workerStart: number = 0;
  readonly redirectStart: number = 0;
  readonly redirectEnd: number = 0;
  readonly fetchStart: number = 0;
  readonly domainLookupStart: number = 0;
  readonly domainLookupEnd: number = 0;
  readonly connectStart: number = 0;
  readonly connectEnd: number = 0;
  readonly secureConnectionStart: number = 0;
  readonly requestStart: number = 0;
  readonly finalResponseHeadersStart: number = 0;
  readonly firstInterimResponseStart: number = 0;
  readonly responseStart: number = 0;
  readonly responseEnd: number = 0;
  readonly transferSize: number = 0;
  readonly encodedBodySize: number = 0;
  readonly decodedBodySize: number = 0;
  readonly responseStatus: number = 0;
  readonly renderBlockingStatus: string = "non-blocking";
  readonly contentType: string = "";
  readonly contentEncoding: string = "";

  constructor(name: string, startTime = 0, duration = 0) {
    super(name, "resource", startTime, duration);
  }

  override toJSON(): Record<string, unknown> {
    return {
      name: this.name,
      entryType: this.entryType,
      startTime: this.startTime,
      duration: this.duration,
      initiatorType: this.initiatorType,
      nextHopProtocol: this.nextHopProtocol,
      workerStart: this.workerStart,
      redirectStart: this.redirectStart,
      redirectEnd: this.redirectEnd,
      fetchStart: this.fetchStart,
      domainLookupStart: this.domainLookupStart,
      domainLookupEnd: this.domainLookupEnd,
      connectStart: this.connectStart,
      connectEnd: this.connectEnd,
      secureConnectionStart: this.secureConnectionStart,
      requestStart: this.requestStart,
      finalResponseHeadersStart: this.finalResponseHeadersStart,
      firstInterimResponseStart: this.firstInterimResponseStart,
      responseStart: this.responseStart,
      responseEnd: this.responseEnd,
      transferSize: this.transferSize,
      encodedBodySize: this.encodedBodySize,
      decodedBodySize: this.decodedBodySize,
      deliveryType: this.deliveryType,
      responseStatus: this.responseStatus,
      renderBlockingStatus: this.renderBlockingStatus,
      contentType: this.contentType,
      contentEncoding: this.contentEncoding,
    };
  }

  override get [Symbol.toStringTag](): string {
    return "PerformanceResourceTiming";
  }
}

export class PerformanceObserverEntryList {
  private readonly _entries: PerformanceEntry[];

  constructor(entries: PerformanceEntry[]) {
    this._entries = entries;
  }

  getEntries(): PerformanceEntry[] {
    return this._entries.slice();
  }

  getEntriesByName(name: string, type?: string): PerformanceEntry[] {
    return this._entries.filter((e) => e.name === name && (type === undefined || e.entryType === type));
  }

  getEntriesByType(type: string): PerformanceEntry[] {
    return this._entries.filter((e) => e.entryType === type);
  }

  get [Symbol.toStringTag](): string {
    return "PerformanceObserverEntryList";
  }
}

export interface PerformanceObserverInit {
  entryTypes?: string[];
  type?: string;
  buffered?: boolean;
}

export type PerformanceObserverCallback = (
  list: PerformanceObserverEntryList,
  observer: PerformanceObserver,
) => void;

const activeObservers = new Set<PerformanceObserver>();

export function _notifyPerformanceObservers(entry: PerformanceEntry): void {
  for (const obs of activeObservers) {
    obs._enqueue(entry);
  }
}

export class PerformanceObserver {
  private readonly _cb: PerformanceObserverCallback;
  private _types: Set<string> = new Set<string>();
  private _queue: PerformanceEntry[] = [];
  private _scheduled = false;

  static readonly supportedEntryTypes: readonly string[] = [
    "dns",
    "function",
    "gc",
    "http",
    "http2",
    "mark",
    "measure",
    "net",
    "node",
    "resource",
  ];

  constructor(callback: PerformanceObserverCallback) {
    this._cb = callback;
  }

  observe(options: PerformanceObserverInit): void {
    if (options.entryTypes) {
      for (let i = 0; i < options.entryTypes.length; i++) {
        this._types.add(options.entryTypes[i]!);
      }
    }
    if (options.type) {
      this._types.add(options.type);
    }
    activeObservers.add(this);
  }

  disconnect(): void {
    activeObservers.delete(this);
    this._types.clear();
    this._queue = [];
  }

  takeRecords(): PerformanceEntry[] {
    const out = this._queue;
    this._queue = [];
    return out;
  }

  _enqueue(entry: PerformanceEntry): void {
    if (!this._types.has(entry.entryType)) return;
    this._queue.push(entry);
    if (!this._scheduled) {
      this._scheduled = true;
      queueMicrotask(() => {
        this._scheduled = false;
        if (this._queue.length === 0) return;
        const batch = this._queue;
        this._queue = [];
        this._cb(new PerformanceObserverEntryList(batch), this);
      });
    }
  }

  get [Symbol.toStringTag](): string {
    return "PerformanceObserver";
  }
}
