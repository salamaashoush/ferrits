// `node:perf_hooks` overlay: adds `createHistogram` and
// `createSlidingWindowHistogram` beside the C-backed `performance` and
// `monitorEventLoopDelay` table.

export * from "tsllvm:internal/perf_hooks";

export interface CreateHistogramOptions {
  lowest?: number | bigint;
  highest?: number | bigint;
  figures?: number;
}

export interface HistogramJSON {
  count: number;
  min: number;
  max: number;
  mean: number;
  exceeds: number;
  stddev: number;
  percentiles: Record<string, number>;
}

const MAX_I64 = 9223372036854775807n;

export class RecordableHistogram {
  #lowest: number;
  #highest: number;
  #samples: number[] = [];
  #exceeds = 0;
  #lastDeltaNs: bigint = 0n;

  constructor(options?: CreateHistogramOptions) {
    const low = options?.lowest !== undefined ? Number(options.lowest) : 1;
    const high = options?.highest !== undefined ? Number(options.highest) : Number.MAX_SAFE_INTEGER;
    const figures = options?.figures ?? 3;
    if (!Number.isInteger(low) || low < 1) {
      throw new RangeError("The value of \"options.lowest\" is out of range");
    }
    if (!Number.isInteger(high) || high < low * 2) {
      throw new RangeError("The value of \"options.highest\" is out of range");
    }
    if (!Number.isInteger(figures) || figures < 1 || figures > 5) {
      throw new RangeError("The value of \"options.figures\" is out of range");
    }
    this.#lowest = low;
    this.#highest = high;
  }

  record(val: number | bigint): void {
    const n = typeof val === "bigint" ? Number(val) : val;
    if (!Number.isInteger(n) || n < 1) {
      throw new RangeError("The value of \"val\" is out of range");
    }
    if (n > this.#highest) {
      this.#exceeds++;
      return;
    }
    const clamped = n < this.#lowest ? this.#lowest : n;
    this.#samples.push(clamped);
  }

  recordDelta(): void {
    const now = process.hrtime.bigint();
    if (this.#lastDeltaNs !== 0n) {
      const delta = now - this.#lastDeltaNs;
      if (delta > 0n) this.record(delta);
    }
    this.#lastDeltaNs = now;
  }

  add(other: RecordableHistogram): void {
    for (let i = 0; i < other.#samples.length; i++) {
      this.record(other.#samples[i]!);
    }
    this.#exceeds += other.#exceeds;
  }

  reset(): void {
    this.#samples = [];
    this.#exceeds = 0;
    this.#lastDeltaNs = 0n;
  }

  get count(): number {
    return this.#samples.length;
  }

  get countBigInt(): bigint {
    return BigInt(this.#samples.length);
  }

  get exceeds(): number {
    return this.#exceeds;
  }

  get exceedsBigInt(): bigint {
    return BigInt(this.#exceeds);
  }

  get min(): number {
    if (this.#samples.length === 0) return Number(MAX_I64);
    let m = this.#samples[0]!;
    for (let i = 1; i < this.#samples.length; i++) {
      if (this.#samples[i]! < m) m = this.#samples[i]!;
    }
    return m;
  }

  get minBigInt(): bigint {
    if (this.#samples.length === 0) return MAX_I64;
    return BigInt(this.min);
  }

  get max(): number {
    if (this.#samples.length === 0) return 0;
    let m = this.#samples[0]!;
    for (let i = 1; i < this.#samples.length; i++) {
      if (this.#samples[i]! > m) m = this.#samples[i]!;
    }
    return m;
  }

  get maxBigInt(): bigint {
    return BigInt(this.max);
  }

  get mean(): number {
    const n = this.#samples.length;
    if (n === 0) return NaN;
    let sum = 0;
    for (let i = 0; i < n; i++) sum += this.#samples[i]!;
    return sum / n;
  }

  get stddev(): number {
    const n = this.#samples.length;
    if (n === 0) return NaN;
    const mean = this.mean;
    let acc = 0;
    for (let i = 0; i < n; i++) {
      const d = this.#samples[i]! - mean;
      acc += d * d;
    }
    return Math.sqrt(acc / n);
  }

  percentile(percentile: number): number {
    if (typeof percentile !== "number" || Number.isNaN(percentile) || percentile <= 0 || percentile > 100) {
      throw new RangeError("The value of \"percentile\" is out of range. It must be > 0 and <= 100");
    }
    const n = this.#samples.length;
    if (n === 0) return 0;
    const sorted = this.#samples.slice().sort((a, b) => a - b);
    const idx = Math.min(n - 1, Math.max(0, Math.ceil((percentile / 100) * n) - 1));
    return sorted[idx]!;
  }

  percentileBigInt(percentile: number): bigint {
    return BigInt(this.percentile(percentile));
  }

  get percentiles(): Map<number, number> {
    const out = new Map<number, number>();
    const n = this.#samples.length;
    if (n === 0) {
      out.set(0, 0);
      return out;
    }
    const sorted = this.#samples.slice().sort((a, b) => a - b);
    out.set(0, sorted[0]!);
    out.set(50, sorted[Math.min(n - 1, Math.max(0, Math.ceil(0.5 * n) - 1))]!);
    out.set(75, sorted[Math.min(n - 1, Math.max(0, Math.ceil(0.75 * n) - 1))]!);
    out.set(100, sorted[n - 1]!);
    return out;
  }

  get percentilesBigInt(): Map<number, bigint> {
    const out = new Map<number, bigint>();
    for (const [k, v] of this.percentiles) {
      out.set(k, BigInt(v));
    }
    return out;
  }

  toJSON(): HistogramJSON {
    const perc: Record<string, number> = {};
    for (const [k, v] of this.percentiles) {
      perc[String(k)] = v;
    }
    return {
      count: this.count,
      min: this.min,
      max: this.max,
      mean: this.mean,
      exceeds: this.exceeds,
      stddev: this.stddev,
      percentiles: perc,
    };
  }
}

export interface SlidingWindowHistogramOptions extends CreateHistogramOptions {
  chunks: number;
  recordsPerChunk?: number;
  chunkDuration?: number;
}

export class SlidingWindowHistogram {
  #chunks: RecordableHistogram[];
  #recordsPerChunk: number;
  #current = 0;
  #inCurrent = 0;

  constructor(options: SlidingWindowHistogramOptions) {
    if (!Number.isInteger(options.chunks) || options.chunks < 1) {
      throw new RangeError("The value of \"options.chunks\" is out of range");
    }
    const hasRecords = options.recordsPerChunk !== undefined;
    const hasDuration = options.chunkDuration !== undefined;
    if (hasRecords === hasDuration) {
      throw new TypeError("The argument 'options' must specify exactly one of \"chunkDuration\" or \"recordsPerChunk\"");
    }
    this.#recordsPerChunk = options.recordsPerChunk ?? 1000;
    this.#chunks = [];
    for (let i = 0; i < options.chunks; i++) {
      this.#chunks.push(new RecordableHistogram(options));
    }
  }

  record(val: number | bigint): void {
    this.#chunks[this.#current]!.record(val);
    this.#inCurrent++;
    if (this.#inCurrent >= this.#recordsPerChunk) {
      this.#inCurrent = 0;
      this.#current = (this.#current + 1) % this.#chunks.length;
      this.#chunks[this.#current]!.reset();
    }
  }

  reset(): void {
    for (let i = 0; i < this.#chunks.length; i++) {
      this.#chunks[i]!.reset();
    }
    this.#current = 0;
    this.#inCurrent = 0;
  }

  snapshot(): RecordableHistogram {
    const merged = new RecordableHistogram();
    for (let i = 0; i < this.#chunks.length; i++) {
      merged.add(this.#chunks[i]!);
    }
    return merged;
  }
}

export function createHistogram(options?: CreateHistogramOptions): RecordableHistogram {
  return new RecordableHistogram(options);
}

export function createSlidingWindowHistogram(
  options: SlidingWindowHistogramOptions,
): SlidingWindowHistogram {
  return new SlidingWindowHistogram(options);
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
}

export class PerformanceMark extends PerformanceEntry {
  constructor(name: string, options?: { startTime?: number; detail?: unknown }) {
    super(name, "mark", options?.startTime ?? performance.now(), 0, options?.detail);
  }
}

export class PerformanceMeasure extends PerformanceEntry {
  constructor(name: string, startTime: number, duration: number, detail?: unknown) {
    super(name, "measure", startTime, duration, detail);
  }
}

export class PerformanceResourceTiming extends PerformanceEntry {
  readonly initiatorType: string = "";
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
  readonly responseStart: number = 0;
  readonly responseEnd: number = 0;
  readonly transferSize: number = 0;
  readonly encodedBodySize: number = 0;
  readonly decodedBodySize: number = 0;

  constructor(name: string, startTime = 0, duration = 0) {
    super(name, "resource", startTime, duration);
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

function notifyObservers(entry: PerformanceEntry): void {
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
}

export class Performance {
  get timeOrigin(): number {
    return performance.timeOrigin;
  }

  now(): number {
    return performance.now();
  }

  mark(name: string, options?: { startTime?: number; detail?: unknown }): PerformanceMark {
    const m = new PerformanceMark(name, options);
    notifyObservers(m);
    return m;
  }

  measure(name: string, startMark?: string, endMark?: string): PerformanceMeasure {
    performance.measure(name, startMark, endMark);
    const m = new PerformanceMeasure(name, performance.now(), 0);
    notifyObservers(m);
    return m;
  }

  toJSON(): Record<string, unknown> {
    return { timeOrigin: this.timeOrigin };
  }
}

export interface EventLoopUtilization {
  idle: number;
  active: number;
  utilization: number;
}

export function eventLoopUtilization(
  utilization1?: EventLoopUtilization,
  utilization2?: EventLoopUtilization,
): EventLoopUtilization {
  const nowActive = performance.now();
  const cur: EventLoopUtilization = { idle: 0, active: nowActive, utilization: nowActive > 0 ? 1 : 0 };
  if (!utilization1) return cur;
  const base = utilization2 ?? utilization1;
  const target = utilization2 ? utilization1 : cur;
  const idle = Math.max(0, target.idle - base.idle);
  const active = Math.max(0, target.active - base.active);
  const total = idle + active;
  return { idle, active, utilization: total > 0 ? active / total : 0 };
}

export function timerify<A extends any[], R>(
  fn: (...args: A) => R,
  options?: { histogram?: RecordableHistogram },
): (...args: A) => R {
  const hist = options?.histogram;
  return (...args: A): R => {
    const start = performance.now();
    const startNs = hist ? process.hrtime.bigint() : 0n;
    try {
      return fn(...args);
    } finally {
      const duration = performance.now() - start;
      if (hist) {
        const elapsed = process.hrtime.bigint() - startNs;
        hist.record(elapsed > 0n ? elapsed : 1n);
      }
      notifyObservers(new PerformanceEntry("timerified", "function", start, duration));
    }
  };
}

export const constants = {
  NODE_PERFORMANCE_GC_MAJOR: 4,
  NODE_PERFORMANCE_GC_MINOR: 1,
  NODE_PERFORMANCE_GC_MINOR_MARK_SWEEP: 2,
  NODE_PERFORMANCE_GC_INCREMENTAL: 8,
  NODE_PERFORMANCE_GC_WEAKCB: 16,
  NODE_PERFORMANCE_GC_FLAGS_NO: 0,
  NODE_PERFORMANCE_GC_FLAGS_CONSTRUCT_RETAINED: 2,
  NODE_PERFORMANCE_GC_FLAGS_FORCED: 4,
  NODE_PERFORMANCE_GC_FLAGS_SYNCHRONOUS_PHANTOM_PROCESSING: 8,
  NODE_PERFORMANCE_GC_FLAGS_ALL_AVAILABLE_GARBAGE: 16,
  NODE_PERFORMANCE_GC_FLAGS_ALL_EXTERNAL_MEMORY: 32,
  NODE_PERFORMANCE_GC_FLAGS_SCHEDULE_IDLE: 64,
  NODE_PERFORMANCE_ENTRY_TYPE_GC: 0,
  NODE_PERFORMANCE_ENTRY_TYPE_HTTP: 1,
  NODE_PERFORMANCE_ENTRY_TYPE_HTTP2: 2,
  NODE_PERFORMANCE_ENTRY_TYPE_NET: 3,
  NODE_PERFORMANCE_ENTRY_TYPE_DNS: 4,
  NODE_PERFORMANCE_ENTRY_TYPE_QUIC: 5,
  NODE_PERFORMANCE_MILESTONE_TIME_ORIGIN_TIMESTAMP: 0,
  NODE_PERFORMANCE_MILESTONE_TIME_ORIGIN: 1,
  NODE_PERFORMANCE_MILESTONE_ENVIRONMENT: 2,
  NODE_PERFORMANCE_MILESTONE_NODE_START: 3,
  NODE_PERFORMANCE_MILESTONE_V8_START: 4,
  NODE_PERFORMANCE_MILESTONE_LOOP_START: 5,
  NODE_PERFORMANCE_MILESTONE_LOOP_EXIT: 6,
  NODE_PERFORMANCE_MILESTONE_BOOTSTRAP_COMPLETE: 7,
} as const;
