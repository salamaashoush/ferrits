// `node:stream`, ported from node's `lib/internal/streams/` at 26.12.1:
// `legacy.js`, `state.js`, `utils.js`, `destroy.js`, `end-of-stream.js`,
// `add-abort-signal.js`, `readable.js`, `writable.js`, `duplex.js`,
// `transform.js`, `passthrough.js`, `from.js` and `pipeline.js`. The order
// events happen in is node's, function for function; the state is node's
// bit set, read through the same getters on `_readableState` and
// `_writableState` that programs and libraries reach for.
//
// TypeScript rather than a table because a stream is a class a program
// extends and constructs. What node's JavaScript reaches by duck typing is a
// member of `Stream` here, declared optional where node's base class has
// none: `_write` on a `Readable` reads as `undefined`, as it does there.
//
// The type parameter is the chunk. It defaults to `any`, which is what
// `@types/node` declares for every chunk, so a program written against that
// compiles unchanged; `Readable<Buffer>` holds its chunks as what they are.

import { EventEmitter } from "node:events";
import type { EventEmitterOptions } from "node:events";
import { StringDecoder } from "node:string_decoder";
import {
  AbortError,
  NodeError,
  NodeTypeError,
  aggregateTwoErrors,
  invalidArgType,
  invalidArgValue,
  methodNotImplemented,
  multipleCallback,
  outOfRange,
  unknownEncoding,
} from "./internal/errors.ts";

type Callback = (error?: Error | null) => void;
type Fn = (...args: any[]) => void;
type Encoding = BufferEncoding | "buffer";

const nop = (_error?: Error | null): void => {};

// `utils.js`: the bits both sides keep in the same positions.
const kObjectMode = 1 << 0;
const kErrorEmitted = 1 << 1;
const kAutoDestroy = 1 << 2;
const kEmitClose = 1 << 3;
const kDestroyed = 1 << 4;
const kClosed = 1 << 5;
const kCloseEmitted = 1 << 6;
const kErrored = 1 << 7;
const kConstructed = 1 << 8;

// `state.js`.
let defaultHighWaterMarkBytes = process.platform === "win32" ? 16 * 1024 : 64 * 1024;
let defaultHighWaterMarkObjectMode = 16;

export function getDefaultHighWaterMark(objectMode: boolean): number {
  return objectMode ? defaultHighWaterMarkObjectMode : defaultHighWaterMarkBytes;
}

export function setDefaultHighWaterMark(objectMode: boolean, value: number): void {
  if (typeof value !== "number") throw invalidArgType("value", "number", value);
  if (!Number.isInteger(value)) throw outOfRange("value", "an integer", value);
  if (value < 0) throw outOfRange("value", ">= 0", value);
  if (objectMode) defaultHighWaterMarkObjectMode = value;
  else defaultHighWaterMarkBytes = value;
}

interface HighWaterMarks {
  highWaterMark?: number | null | undefined;
  readableHighWaterMark?: number | undefined;
  writableHighWaterMark?: number | undefined;
}

export function getHighWaterMark(objectMode: boolean, options: HighWaterMarks, duplexKey: "readableHighWaterMark" | "writableHighWaterMark", isDuplex: boolean): number {
  const hwm = options.highWaterMark != null
    ? options.highWaterMark
    : isDuplex
      ? (duplexKey === "readableHighWaterMark" ? options.readableHighWaterMark : options.writableHighWaterMark)
      : null;
  if (hwm != null) {
    if (!Number.isInteger(hwm) || hwm < 0) {
      throw invalidArgValue(isDuplex ? `options.${duplexKey}` : "options.highWaterMark", hwm);
    }
    return Math.floor(hwm);
  }
  return getDefaultHighWaterMark(objectMode);
}

// What the two states read of a constructor's options.
interface StateOptions {
  objectMode?: boolean | undefined;
  readableObjectMode?: boolean | undefined;
  writableObjectMode?: boolean | undefined;
  highWaterMark?: number | null | undefined;
  readableHighWaterMark?: number | undefined;
  writableHighWaterMark?: number | undefined;
  emitClose?: boolean | undefined;
  autoDestroy?: boolean | undefined;
  defaultEncoding?: BufferEncoding | undefined;
  encoding?: BufferEncoding | undefined;
  decodeStrings?: boolean | undefined;
}

export interface StreamOptions<S> extends EventEmitterOptions {
  emitClose?: boolean | undefined;
  highWaterMark?: number | undefined;
  objectMode?: boolean | undefined;
  autoDestroy?: boolean | undefined;
  signal?: AbortSignal | undefined;
  construct?(this: S, callback: (error?: Error | null) => void): void;
  destroy?(this: S, error: Error | null, callback: (error?: Error | null) => void): void;
}

export interface ReadableOptions<T = any> extends StreamOptions<Readable<T>> {
  encoding?: BufferEncoding | undefined;
  read?(this: Readable<T>, size: number): void;
}

export interface WritableOptions<T = any> extends StreamOptions<Writable<T>> {
  decodeStrings?: boolean | undefined;
  defaultEncoding?: BufferEncoding | undefined;
  write?(this: Writable<T>, chunk: Chunk<T>, encoding: BufferEncoding, callback: (error?: Error | null) => void): void;
  writev?(this: Writable<T>, chunks: WriteChunk<T>[], callback: (error?: Error | null) => void): void;
  final?(this: Writable<T>, callback: (error?: Error | null) => void): void;
}

export interface DuplexOptions<R = any, W = any> extends StreamOptions<Duplex<R, W>> {
  allowHalfOpen?: boolean | undefined;
  readable?: boolean | undefined;
  writable?: boolean | undefined;
  readableObjectMode?: boolean | undefined;
  writableObjectMode?: boolean | undefined;
  readableHighWaterMark?: number | undefined;
  writableHighWaterMark?: number | undefined;
  encoding?: BufferEncoding | undefined;
  decodeStrings?: boolean | undefined;
  defaultEncoding?: BufferEncoding | undefined;
  read?(this: Duplex<R, W>, size: number): void;
  write?(this: Duplex<R, W>, chunk: Chunk<W>, encoding: BufferEncoding, callback: (error?: Error | null) => void): void;
  writev?(this: Duplex<R, W>, chunks: WriteChunk<W>[], callback: (error?: Error | null) => void): void;
  final?(this: Duplex<R, W>, callback: (error?: Error | null) => void): void;
}

export interface TransformOptions<R = any, W = any> extends DuplexOptions<R, W> {
  transform?(this: Transform<R, W>, chunk: Chunk<W>, encoding: BufferEncoding, callback: TransformCallback): void;
  flush?(this: Transform<R, W>, callback: TransformCallback): void;
}

export type TransformCallback = (error?: Error | null, data?: any) => void;

interface UnpipeInfo {
  hasUnpiped: boolean;
}

export interface PipeOptions {
  end?: boolean | undefined;
}

// `legacy.js`. The base every stream extends, and where everything one
// stream asks of another lives: node finds these by name on whatever it was
// handed, and here they are members of the base, the ones node's base lacks
// declared without a body so they read as `undefined` until a side has one.
export class Stream extends EventEmitter {
  _readableState: ReadableStateBase | undefined;
  _writableState: WritableStateBase | undefined;
  // `destroyer` marks a stream it could not destroy any other way.
  _isDestroyedMark: boolean;

  constructor(opts?: EventEmitterOptions) {
    super(opts);
    this._readableState = undefined;
    this._writableState = undefined;
    this._isDestroyedMark = false;
  }

  _read?(size: number): void;
  _construct?(callback: Callback): void;
  _destroy?(error: Error | null, callback: Callback): void;
  read?(size?: number): any;
  push?(chunk: any, encoding?: BufferEncoding): boolean;
  write?(chunk: any, encoding?: any, callback?: Callback): boolean;
  end?(chunk?: any, encoding?: any, callback?: any): this;
  destroy?(error?: Error | null, callback?: Callback): this;
  pause?(): this;
  resume?(): this;
  unpipe?(dest?: Stream): this;

  get readable(): boolean | undefined {
    return undefined;
  }
  set readable(_value: boolean | undefined) {}
  get writable(): boolean | undefined {
    return undefined;
  }
  set writable(_value: boolean | undefined) {}
  get destroyed(): boolean | undefined {
    return undefined;
  }
  get closed(): boolean | undefined {
    return undefined;
  }
  get readableEnded(): boolean | undefined {
    return undefined;
  }
  get writableEnded(): boolean | undefined {
    return undefined;
  }
  get writableFinished(): boolean | undefined {
    return undefined;
  }
  get writableNeedDrain(): boolean | undefined {
    return undefined;
  }
  get readableDidRead(): boolean | undefined {
    return undefined;
  }
  get readableAborted(): boolean | undefined {
    return undefined;
  }
  get allowHalfOpen(): boolean | undefined {
    return undefined;
  }
  set allowHalfOpen(_value: boolean | undefined) {}

  pipe<D extends Stream>(dest: D, options?: PipeOptions): D {
    return legacyPipe(this, dest, options);
  }
}

function legacyPipe<D extends Stream>(source: Stream, dest: D, options?: PipeOptions): D {
  function ondata(chunk: any): void {
    if (dest.writable && dest.write!(chunk) === false && typeof source.pause === "function") {
      source.pause!();
    }
  }
  source.on("data", ondata);

  function ondrain(): void {
    if (source.readable && typeof source.resume === "function") {
      source.resume!();
    }
  }
  dest.on("drain", ondrain);

  let didOnEnd = false;
  function onend(): void {
    if (didOnEnd) return;
    didOnEnd = true;
    dest.end!();
  }
  function onclose(): void {
    if (didOnEnd) return;
    didOnEnd = true;
    if (typeof dest.destroy === "function") dest.destroy!();
  }
  if (!isStdio(dest) && (!options || options.end !== false)) {
    source.on("end", onend);
    source.on("close", onclose);
  }

  function onerrorOf(self: Stream): (er: Error) => void {
    return (er: Error): void => {
      cleanup();
      if (self.listenerCount("error") === 0) self.emit("error", er);
    };
  }
  const onerrorSource = onerrorOf(source);
  const onerrorDest = onerrorOf(dest);
  source.prependListener("error", onerrorSource);
  dest.prependListener("error", onerrorDest);

  function cleanup(): void {
    source.removeListener("data", ondata);
    dest.removeListener("drain", ondrain);
    source.removeListener("end", onend);
    source.removeListener("close", onclose);
    source.removeListener("error", onerrorSource);
    dest.removeListener("error", onerrorDest);
    source.removeListener("end", cleanup);
    source.removeListener("close", cleanup);
    dest.removeListener("close", cleanup);
  }
  source.on("end", cleanup);
  source.on("close", cleanup);
  dest.on("close", cleanup);
  dest.emit("pipe", source);
  return dest;
}

// `process.stdout` and `process.stderr` are never ended by a pipe into them.
function isStdio(_dest: Stream): boolean {
  return false;
}

// ------------------------------------------------------------------ utils.js

function isReadableNodeStream(obj: Stream | null | undefined, strict: boolean = false): boolean {
  return !!(
    obj &&
    typeof obj.pipe === "function" &&
    typeof obj.on === "function" &&
    (!strict || (typeof obj.pause === "function" && typeof obj.resume === "function")) &&
    (!obj._writableState || obj._readableState?.readable !== false) &&
    (!obj._writableState || obj._readableState)
  );
}

function isWritableNodeStream(obj: Stream | null | undefined): boolean {
  return !!(
    obj &&
    typeof obj.write === "function" &&
    typeof obj.on === "function" &&
    (!obj._readableState || obj._writableState?.writable !== false)
  );
}

function isDuplexNodeStream(obj: Stream | null | undefined): boolean {
  return !!(
    obj &&
    typeof obj.pipe === "function" && obj._readableState &&
    typeof obj.on === "function" &&
    typeof obj.write === "function"
  );
}

function isNodeStream(obj: unknown): obj is Stream {
  return obj instanceof Stream;
}

export function isDestroyed(stream: Stream): boolean {
  const state = stream._writableState ?? stream._readableState;
  return !!(stream.destroyed || stream._isDestroyedMark || state?.destroyed);
}

function isWritableEnded(stream: Stream): boolean | null {
  if (!isWritableNodeStream(stream)) return null;
  if (stream.writableEnded === true) return true;
  const wState = stream._writableState;
  if (wState?.errored) return false;
  if (wState === undefined) return null;
  return wState.ended;
}

function isWritableFinished(stream: Stream, strict?: boolean): boolean | null {
  if (!isWritableNodeStream(stream)) return null;
  if (stream.writableFinished === true) return true;
  const wState = stream._writableState;
  if (wState?.errored) return false;
  if (wState === undefined) return null;
  return !!(wState.finished || (strict === false && wState.ended === true && wState.length === 0));
}

function isReadableFinished(stream: Stream, strict?: boolean): boolean | null {
  if (!isReadableNodeStream(stream)) return null;
  const rState = stream._readableState;
  if (rState?.errored) return false;
  if (rState === undefined) return null;
  return !!(rState.endEmitted || (strict === false && rState.ended === true && rState.length === 0));
}

export function isReadable(stream: Stream): boolean | null {
  if (typeof stream?.readable !== "boolean") return null;
  if (isDestroyed(stream)) return false;
  return isReadableNodeStream(stream) && stream.readable && !isReadableFinished(stream);
}

export function isWritable(stream: Stream): boolean | null {
  if (typeof stream?.writable !== "boolean") return null;
  if (isDestroyed(stream)) return false;
  return isWritableNodeStream(stream) && stream.writable && !isWritableEnded(stream);
}

function isFinished(stream: Stream, opts?: { readable?: boolean; writable?: boolean }): boolean {
  if (isDestroyed(stream)) return true;
  if (opts?.readable !== false && isReadable(stream)) return false;
  if (opts?.writable !== false && isWritable(stream)) return false;
  return true;
}

function isWritableErrored(stream: Stream): Error | null {
  return stream._writableState?.errored ?? null;
}

function isReadableErrored(stream: Stream): Error | null {
  return stream._readableState?.errored ?? null;
}

function isClosed(stream: Stream): boolean | null {
  const wState = stream._writableState;
  const rState = stream._readableState;
  if (wState !== undefined || rState !== undefined) {
    return !!(wState?.closed || rState?.closed);
  }
  return null;
}

function willEmitClose(stream: Stream): boolean {
  const state = stream._writableState ?? stream._readableState;
  return !!(state?.autoDestroy && state.emitClose && state.closed === false);
}

export function isDisturbed(stream: Stream): boolean {
  return !!(stream && (stream.readableDidRead || stream.readableAborted));
}

export function isErrored(stream: Stream): boolean {
  const r = stream._readableState;
  const w = stream._writableState;
  if (r !== undefined) return r.errorEmitted || !!r.errored;
  if (w !== undefined) return w.errorEmitted || !!w.errored;
  return false;
}

// ---------------------------------------------------------------- destroy.js

function checkError(err: Error | null | undefined, w: WritableStateBase | undefined, r: ReadableStateBase | undefined): void {
  if (err) {
    if (w && !w.errored) w.errored = err;
    if (r && !r.errored) r.errored = err;
  }
}

function destroyStream(self: Stream, err: Error | null | undefined, cb: Callback | undefined): void {
  const r = self._readableState;
  const w = self._writableState;
  const s = (w ?? r)!;
  if ((w && (w.bits & kDestroyed) !== 0) || (r && (r.bits & kDestroyed) !== 0)) {
    if (typeof cb === "function") cb();
    return;
  }
  // Destroyed before any callback fires, so a `destroy()` inside one is a
  // no-op rather than a second teardown.
  checkError(err, w, r);
  if (w) w.bits |= kDestroyed;
  if (r) r.bits |= kDestroyed;
  if ((s.bits & kConstructed) === 0) {
    self.once(kDestroy, (er?: Error | null) => {
      _destroy(self, aggregateTwoErrors(er, err), cb);
    });
  } else {
    _destroy(self, err, cb);
  }
}

function _destroy(self: Stream, err: Error | null | undefined, cb: Callback | undefined): void {
  let called = false;
  function onDestroy(err?: Error | null): void {
    if (called) return;
    called = true;
    const r = self._readableState;
    const w = self._writableState;
    checkError(err, w, r);
    if (w) w.bits |= kClosed;
    if (r) r.bits |= kClosed;
    if (typeof cb === "function") cb(err);
    if (err) process.nextTick(() => emitErrorCloseNT(self, err));
    else process.nextTick(() => emitCloseNT(self));
  }
  try {
    self._destroy!(err || null, onDestroy);
  } catch (e) {
    onDestroy(e as Error);
  }
}

function emitErrorCloseNT(self: Stream, err: Error): void {
  emitErrorNT(self, err);
  emitCloseNT(self);
}

function emitCloseNT(self: Stream): void {
  const r = self._readableState;
  const w = self._writableState;
  if (w) w.bits |= kCloseEmitted;
  if (r) r.bits |= kCloseEmitted;
  if ((w && (w.bits & kEmitClose) !== 0) || (r && (r.bits & kEmitClose) !== 0)) {
    self.emit("close");
  }
}

function emitErrorNT(self: Stream, err: Error): void {
  const r = self._readableState;
  const w = self._writableState;
  if ((w && (w.bits & kErrorEmitted) !== 0) || (r && (r.bits & kErrorEmitted) !== 0)) return;
  if (w) w.bits |= kErrorEmitted;
  if (r) r.bits |= kErrorEmitted;
  self.emit("error", err);
}

function undestroy(self: Stream): void {
  const r = self._readableState;
  const w = self._writableState;
  if (r) {
    r.constructed = true;
    r.closed = false;
    r.closeEmitted = false;
    r.destroyed = false;
    r.errored = null;
    r.errorEmitted = false;
    r.reading = false;
    r.fastChunk = null;
    r.ended = r.readable === false;
    r.endEmitted = r.readable === false;
  }
  if (w) {
    w.constructed = true;
    w.destroyed = false;
    w.closed = false;
    w.closeEmitted = false;
    w.errored = null;
    w.errorEmitted = false;
    w.finalCalled = false;
    w.prefinished = false;
    w.ended = w.writable === false;
    w.ending = w.writable === false;
    w.finished = w.writable === false;
  }
}

export function errorOrDestroy(stream: Stream, err: Error, sync?: boolean): void {
  // Emitted in the same tick unless the stream opted into autoDestroy,
  // which node keeps for compatibility.
  const r = stream._readableState;
  const w = stream._writableState;
  if ((w && (w.bits & kDestroyed) !== 0) || (r && (r.bits & kDestroyed) !== 0)) return;
  if ((r && (r.bits & kAutoDestroy) !== 0) || (w && (w.bits & kAutoDestroy) !== 0)) {
    stream.destroy!(err);
  } else if (err) {
    if (w && (w.bits & kErrored) === 0) w.errored = err;
    if (r && (r.bits & kErrored) === 0) r.errored = err;
    if (sync) process.nextTick(() => emitErrorNT(stream, err));
    else emitErrorNT(stream, err);
  }
}

const kDestroy: unique symbol = Symbol("kDestroy");
const kConstruct: unique symbol = Symbol("kConstruct");

function construct(stream: Stream, cb: () => void): void {
  if (typeof stream._construct !== "function") return;
  const r = stream._readableState;
  const w = stream._writableState;
  if (r) r.bits &= ~kConstructed;
  if (w) w.bits &= ~kConstructed;
  stream.once(kConstruct, cb);
  // A duplex constructs once for both sides.
  if (stream.listenerCount(kConstruct) > 1) return;
  process.nextTick(() => constructNT(stream));
}

function constructNT(stream: Stream): void {
  let called = false;
  function onConstruct(err?: Error | null): void {
    if (called) {
      errorOrDestroy(stream, err ?? multipleCallback());
      return;
    }
    called = true;
    const r = stream._readableState;
    const w = stream._writableState;
    const s = (w ?? r)!;
    if (r) r.bits |= kConstructed;
    if (w) w.bits |= kConstructed;
    if (s.destroyed) stream.emit(kDestroy, err);
    else if (err) errorOrDestroy(stream, err, true);
    else stream.emit(kConstruct);
  }
  try {
    stream._construct!((err?: Error | null) => {
      process.nextTick(() => onConstruct(err));
    });
  } catch (err) {
    process.nextTick(() => onConstruct(err as Error));
  }
}

/// Destroy whatever this is, the way `pipeline` and the async iterator
/// tear a stream down: with an `AbortError` where it had not finished.
export function destroyer(stream: Stream, err: Error | null | undefined): void {
  if (!stream || isDestroyed(stream)) return;
  if (!err && !isFinished(stream)) err = new AbortError();
  if (typeof stream.destroy === "function") {
    stream.destroy!(err);
  } else if (err) {
    const e = err;
    process.nextTick(() => {
      stream.emit("error", e);
      process.nextTick(() => stream.emit("close"));
    });
  } else {
    process.nextTick(() => stream.emit("close"));
  }
  if (!stream.destroyed) stream._isDestroyedMark = true;
}

// ----------------------------------------------------------- end-of-stream.js

export interface FinishedOptions {
  error?: boolean | undefined;
  readable?: boolean | undefined;
  writable?: boolean | undefined;
  signal?: AbortSignal | undefined;
  cleanup?: boolean | undefined;
}

function getEosErrored(stream: Stream): Error | null {
  return isWritableErrored(stream) || isReadableErrored(stream) || null;
}

function getEosOnCloseError(stream: Stream, readable: boolean, readableFinished: boolean | null, writable: boolean, writableFinished: boolean | null): Error | null {
  const errored = getEosErrored(stream);
  if (errored) return errored;
  if (readable && !readableFinished && isReadableNodeStream(stream, true)) {
    if (!isReadableFinished(stream, false)) return prematureClose();
  }
  if (writable && !writableFinished) {
    if (!isWritableFinished(stream, false)) return prematureClose();
  }
  return null;
}

function prematureClose(): NodeError {
  return new NodeError("ERR_STREAM_PREMATURE_CLOSE", "Premature close");
}

/// `stream.finished(stream[, options], callback)`: the callback once, when
/// the stream has ended, finished, errored or closed early, and a function
/// that takes every listener this added back off.
export function eos(stream: Stream, options: FinishedOptions | Callback | null | undefined, cb?: Callback): () => void {
  let opts: FinishedOptions;
  let callback: Callback;
  if (typeof options === "function") {
    callback = options;
    opts = {};
  } else {
    if (typeof cb !== "function") throw invalidArgType("callback", "function", cb);
    callback = cb;
    opts = options ?? {};
  }
  if (!isNodeStream(stream)) {
    throw invalidArgType("stream", ["ReadableStream", "WritableStream", "Stream"], stream);
  }
  const readable = opts.readable ?? isReadableNodeStream(stream);
  const writable = opts.writable ?? isWritableNodeStream(stream);
  let emitsClose = willEmitClose(stream) &&
    isReadableNodeStream(stream) === readable &&
    isWritableNodeStream(stream) === writable;
  let writableFinished = isWritableFinished(stream, false);
  let readableFinished = isReadableFinished(stream, false);
  const wState = stream._writableState;
  const rState = stream._readableState;

  // `undefined` while it has yet to be decided, `null` for no error.
  let immediate: Error | null | undefined = undefined;
  if (isClosed(stream)) {
    immediate = getEosOnCloseError(stream, readable, readableFinished, writable, writableFinished);
  } else if (wState?.errorEmitted || rState?.errorEmitted) {
    if (!emitsClose) immediate = getEosErrored(stream);
  } else if (
    !readable &&
    (!emitsClose || isReadable(stream)) &&
    (writableFinished || isWritable(stream) === false) &&
    (wState === undefined || wState.pendingcb === 0)
  ) {
    immediate = getEosErrored(stream);
  } else if (
    !writable &&
    (!emitsClose || isWritable(stream)) &&
    (readableFinished || isReadable(stream) === false)
  ) {
    immediate = getEosErrored(stream);
  }

  let cleanup = (): void => {
    callback = nop;
  };
  if (immediate !== undefined) {
    if (opts.error !== false) {
      stream.on("error", nop);
      cleanup = () => {
        callback = nop;
        stream.removeListener("error", nop);
      };
    }
  } else if (opts.signal?.aborted) {
    immediate = new AbortError(undefined, { cause: opts.signal.reason });
  }
  if (immediate !== undefined) {
    const result = immediate;
    process.nextTick(() => {
      if (result === null) callback();
      else callback(result);
    });
    return cleanup;
  }

  let called = false;
  const original = callback;
  callback = (err?: Error | null): void => {
    if (called) return;
    called = true;
    original(err);
  };

  const onlegacyfinish = (): void => {
    if (!stream.writable) onfinish();
  };
  const onfinish = (): void => {
    writableFinished = true;
    // A stream destroyed by now is being driven by something other than
    // its own state, which is what `willEmitClose` trusted.
    if (stream.destroyed) emitsClose = false;
    if (emitsClose && (!stream.readable || readable)) return;
    if (!readable || readableFinished) callback();
  };
  const onend = (): void => {
    readableFinished = true;
    if (stream.destroyed) emitsClose = false;
    if (emitsClose && (!stream.writable || writable)) return;
    if (!writable || writableFinished) callback();
  };
  const onerror = (err: Error): void => {
    callback(err);
  };
  const onclose = (): void => {
    const error = getEosOnCloseError(stream, readable, readableFinished, writable, writableFinished);
    if (error === null) callback();
    else callback(error);
  };

  if (writable && !wState) {
    stream.on("end", onlegacyfinish);
    stream.on("close", onlegacyfinish);
  }
  stream.on("end", onend);
  stream.on("finish", onfinish);
  if (opts.error !== false) stream.on("error", onerror);
  stream.on("close", onclose);

  cleanup = () => {
    callback = nop;
    stream.removeListener("end", onlegacyfinish);
    stream.removeListener("close", onlegacyfinish);
    stream.removeListener("finish", onfinish);
    stream.removeListener("end", onend);
    stream.removeListener("error", onerror);
    stream.removeListener("close", onclose);
  };

  const signal = opts.signal;
  if (signal) {
    const abort = (): void => {
      const endCallback = callback;
      cleanup();
      endCallback(new AbortError(undefined, { cause: signal.reason }));
    };
    signal.addEventListener("abort", abort, { once: true });
    const withAbort = callback;
    let done = false;
    callback = (err?: Error | null): void => {
      if (done) return;
      done = true;
      signal.removeEventListener("abort", abort);
      withAbort(err);
    };
  }
  return cleanup;
}

export const finished: typeof eos = eos;

/// `stream/promises`' `finished`.
export function finishedPromise(stream: Stream, opts?: FinishedOptions | null): Promise<void> {
  let autoCleanup = false;
  const options = opts ?? {};
  if (options.cleanup) autoCleanup = options.cleanup;
  return new Promise<void>((resolve, reject) => {
    const cleanup = eos(stream, options, (err?: Error | null) => {
      if (autoCleanup) cleanup();
      if (err) reject(err);
      else resolve();
    });
  });
}

// ---------------------------------------------------------- add-abort-signal

export function addAbortSignal<S extends Stream>(signal: AbortSignal, stream: S): S {
  if (!(signal instanceof AbortSignal)) {
    throw invalidArgType("signal", "AbortSignal", signal);
  }
  if (!isNodeStream(stream)) {
    throw invalidArgType("stream", ["ReadableStream", "WritableStream", "Stream"], stream);
  }
  return addAbortSignalNoValidate(signal, stream);
}

function addAbortSignalNoValidate<S extends Stream>(signal: AbortSignal, stream: S): S {
  const onAbort = (): void => {
    stream.destroy!(new AbortError(undefined, { cause: signal.reason }));
  };
  if (signal.aborted) {
    onAbort();
  } else {
    signal.addEventListener("abort", onAbort, { once: true });
    eos(stream, () => signal.removeEventListener("abort", onAbort));
  }
  return stream;
}

// --------------------------------------------------------------- readable.js

const kEnded = 1 << 9;
const kEndEmitted = 1 << 10;
const kReading = 1 << 11;
const kSync = 1 << 12;
const kNeedReadable = 1 << 13;
const kEmittedReadable = 1 << 14;
const kReadableListening = 1 << 15;
const kResumeScheduled = 1 << 16;
const kMultiAwaitDrain = 1 << 17;
const kReadingMore = 1 << 18;
const kDataEmitted = 1 << 19;
const kDefaultUTF8Encoding = 1 << 20;
const kDecoder = 1 << 21;
const kEncoding = 1 << 22;
const kHasFlowing = 1 << 23;
const kFlowing = 1 << 24;
const kHasPaused = 1 << 25;
const kPaused = 1 << 26;
const kDataListening = 1 << 27;
const kEndScheduled = 1 << 28;
const kEofReadablePending = 1 << 29;
// Set only while `flowSync` is inside `_read`, where `push` keeps the chunk
// on `fastChunk` rather than in the buffer.
const kFastPush = 1 << 30;

/// What node's `ReadableState` holds that does not depend on the chunk type,
/// which is everything the code common to both sides reads.
export class ReadableStateBase {
  bits: number;
  highWaterMark: number;
  length = 0;
  // The chunk `flowSync` read ahead, kept off the buffer.
  fastChunk: Buffer | null = null;
  // The one `pipe` destination's `data` listener and its pause, which
  // `flowSync` writes past `emit` for.
  pipeOnData: ((chunk: any) => void) | null = null;
  pipePause: (() => void) | null = null;
  #pipes: Stream[] | null = null;
  awaitDrainWriters: Stream | Set<Stream> | null = null;
  // A duplex constructed with `readable: false` says so here, which is the
  // only place node keeps it.
  readable: boolean | undefined = undefined;
  #errored: Error | null = null;
  #defaultEncoding: BufferEncoding = "utf8";
  #decoder: StringDecoder | null = null;
  #encoding: BufferEncoding | null = null;

  constructor(options: StateOptions | undefined, isDuplex: boolean) {
    this.bits = kEmitClose | kAutoDestroy | kConstructed | kSync;
    if (options?.objectMode) this.bits |= kObjectMode;
    if (isDuplex && options?.readableObjectMode) this.bits |= kObjectMode;
    this.highWaterMark = options
      ? getHighWaterMark((this.bits & kObjectMode) !== 0, options, "readableHighWaterMark", isDuplex)
      : getDefaultHighWaterMark(false);
    if (options && options.emitClose === false) this.bits &= ~kEmitClose;
    if (options && options.autoDestroy === false) this.bits &= ~kAutoDestroy;
    const defaultEncoding = options?.defaultEncoding;
    if (defaultEncoding == null || defaultEncoding === "utf8" || defaultEncoding === "utf-8") {
      this.bits |= kDefaultUTF8Encoding;
    } else if (Buffer.isEncoding(defaultEncoding)) {
      this.defaultEncoding = defaultEncoding;
    } else {
      throw unknownEncoding(defaultEncoding);
    }
    if (options?.encoding) {
      this.decoder = new StringDecoder(options.encoding);
      this.encoding = options.encoding;
    }
  }

  #flag(bit: number): boolean {
    return (this.bits & bit) !== 0;
  }
  #set(bit: number, value: boolean): void {
    if (value) this.bits |= bit;
    else this.bits &= ~bit;
  }

  get objectMode(): boolean { return this.#flag(kObjectMode); }
  set objectMode(v: boolean) { this.#set(kObjectMode, v); }
  get ended(): boolean { return this.#flag(kEnded); }
  set ended(v: boolean) { this.#set(kEnded, v); }
  get endEmitted(): boolean { return this.#flag(kEndEmitted); }
  set endEmitted(v: boolean) { this.#set(kEndEmitted, v); }
  get reading(): boolean { return this.#flag(kReading); }
  set reading(v: boolean) { this.#set(kReading, v); }
  get constructed(): boolean { return this.#flag(kConstructed); }
  set constructed(v: boolean) { this.#set(kConstructed, v); }
  get sync(): boolean { return this.#flag(kSync); }
  set sync(v: boolean) { this.#set(kSync, v); }
  get needReadable(): boolean { return this.#flag(kNeedReadable); }
  set needReadable(v: boolean) { this.#set(kNeedReadable, v); }
  get emittedReadable(): boolean { return this.#flag(kEmittedReadable); }
  set emittedReadable(v: boolean) { this.#set(kEmittedReadable, v); }
  get readableListening(): boolean { return this.#flag(kReadableListening); }
  set readableListening(v: boolean) { this.#set(kReadableListening, v); }
  get resumeScheduled(): boolean { return this.#flag(kResumeScheduled); }
  set resumeScheduled(v: boolean) { this.#set(kResumeScheduled, v); }
  get errorEmitted(): boolean { return this.#flag(kErrorEmitted); }
  set errorEmitted(v: boolean) { this.#set(kErrorEmitted, v); }
  get emitClose(): boolean { return this.#flag(kEmitClose); }
  set emitClose(v: boolean) { this.#set(kEmitClose, v); }
  get autoDestroy(): boolean { return this.#flag(kAutoDestroy); }
  set autoDestroy(v: boolean) { this.#set(kAutoDestroy, v); }
  get destroyed(): boolean { return this.#flag(kDestroyed); }
  set destroyed(v: boolean) { this.#set(kDestroyed, v); }
  get closed(): boolean { return this.#flag(kClosed); }
  set closed(v: boolean) { this.#set(kClosed, v); }
  get closeEmitted(): boolean { return this.#flag(kCloseEmitted); }
  set closeEmitted(v: boolean) { this.#set(kCloseEmitted, v); }
  get multiAwaitDrain(): boolean { return this.#flag(kMultiAwaitDrain); }
  set multiAwaitDrain(v: boolean) { this.#set(kMultiAwaitDrain, v); }
  get readingMore(): boolean { return this.#flag(kReadingMore); }
  set readingMore(v: boolean) { this.#set(kReadingMore, v); }
  get dataEmitted(): boolean { return this.#flag(kDataEmitted); }
  set dataEmitted(v: boolean) { this.#set(kDataEmitted, v); }

  get errored(): Error | null {
    return (this.bits & kErrored) !== 0 ? this.#errored : null;
  }
  set errored(value: Error | null) {
    if (value) {
      this.#errored = value;
      this.bits |= kErrored;
    } else {
      this.bits &= ~kErrored;
    }
  }

  get defaultEncoding(): BufferEncoding {
    return (this.bits & kDefaultUTF8Encoding) !== 0 ? "utf8" : this.#defaultEncoding;
  }
  set defaultEncoding(value: BufferEncoding) {
    if (value === "utf8" || value === "utf-8") {
      this.bits |= kDefaultUTF8Encoding;
    } else {
      this.bits &= ~kDefaultUTF8Encoding;
      this.#defaultEncoding = value;
    }
  }

  get decoder(): StringDecoder | null {
    return (this.bits & kDecoder) !== 0 ? this.#decoder : null;
  }
  set decoder(value: StringDecoder | null) {
    if (value) {
      this.#decoder = value;
      this.bits |= kDecoder;
    } else {
      this.bits &= ~kDecoder;
    }
  }

  get encoding(): BufferEncoding | null {
    return (this.bits & kEncoding) !== 0 ? this.#encoding : null;
  }
  set encoding(value: BufferEncoding | null) {
    if (value) {
      this.#encoding = value;
      this.bits |= kEncoding;
    } else {
      this.bits &= ~kEncoding;
    }
  }

  get flowing(): boolean | null {
    return (this.bits & kHasFlowing) !== 0 ? (this.bits & kFlowing) !== 0 : null;
  }
  set flowing(value: boolean | null) {
    if (value == null) {
      this.bits &= ~(kHasFlowing | kFlowing);
    } else if (value) {
      this.bits |= kHasFlowing | kFlowing;
    } else {
      this.bits |= kHasFlowing;
      this.bits &= ~kFlowing;
    }
  }

  get pipes(): Stream[] {
    const pipes = this.#pipes;
    if (pipes !== null) return pipes;
    const fresh: Stream[] = [];
    this.#pipes = fresh;
    return fresh;
  }
  set pipes(value: Stream[]) {
    this.#pipes = value;
  }
  pipesOrNull(): Stream[] | null {
    return this.#pipes;
  }
  clearPipes(): void {
    this.#pipes = null;
  }

  get pipesCount(): number {
    return this.#pipes !== null ? this.#pipes.length : 0;
  }

  get paused(): boolean {
    return (this.bits & kPaused) !== 0;
  }
  set paused(value: boolean) {
    this.bits |= kHasPaused;
    if (value) this.bits |= kPaused;
    else this.bits &= ~kPaused;
  }

  // The decoder's own, under the one name node reads it by.
  decoderValue(): StringDecoder {
    return this.#decoder!;
  }
  erroredValue(): Error | null {
    return this.#errored;
  }

  /// Mark a listener-free, buffer-empty dumped stream as ended and closed.
  _markDumpedEnded(): void {
    this.bits = (this.bits | kEnded | kEndEmitted | kDestroyed | kClosed | kCloseEmitted | kHasFlowing | kFlowing) & ~(kReading | kEofReadablePending);
  }

  /// Fast EOF transition for a listener-free, buffer-empty sync stream (e.g.
  /// bodyless HTTP GET in `parserOnMessageComplete`), equivalent to
  /// `push(null)` -> `onEofChunk`. Returns `true` if handled in place.
  _tryMarkSyncEof(): boolean {
    if (
      this.length === 0 &&
      (this.bits & (kFastPush | kObjectMode | kEnded | kDecoder | kFlowing | kNeedReadable | kSync)) === kSync
    ) {
      this.bits = (this.bits & ~kReading) | kEnded | kEofReadablePending;
      return true;
    }
    return false;
  }
}

// What a chunk is held as: the stream's own type in object mode, and the
// `Buffer` or the decoded string in byte mode.
export type Chunk<T> = T | Buffer | string;

export class ReadableState<T = any> extends ReadableStateBase {
  #buffer: (Chunk<T> | null)[] | null = null;
  bufferIndex = 0;

  constructor(options?: StateOptions, isDuplexOrStream?: boolean | Stream, isDuplex?: boolean) {
    const duplex = typeof isDuplex === "boolean"
      ? isDuplex
      : typeof isDuplexOrStream === "boolean"
        ? isDuplexOrStream
        : false;
    super(options, duplex);
  }

  get buffer(): (Chunk<T> | null)[] {
    const buf = this.#buffer;
    if (buf !== null) return buf;
    const fresh: (Chunk<T> | null)[] = [];
    this.#buffer = fresh;
    return fresh;
  }
  set buffer(value: (Chunk<T> | null)[]) {
    this.#buffer = value;
  }
  bufferOrNull(): (Chunk<T> | null)[] | null {
    return this.#buffer;
  }
  clearBuffer(): void {
    this.#buffer = null;
    this.bufferIndex = 0;
  }
}

class ReadableStateValue extends ReadableState<any> {
  constructor(options?: StateOptions, isDuplexOrStream?: boolean | Stream, isDuplex?: boolean) {
    super(options, isDuplexOrStream, isDuplex);
  }
}

function onReadableConstructed<T>(stream: Readable<T>, state: ReadableState<T>): void {
  if ((state.bits & kNeedReadable) !== 0) maybeReadMore(stream, state);
}

// `close` takes the `hadError` a socket passes, `net.Socket` being the
// `Duplex` most programs listen to and the one whose map says so.
type ReadableListener<T, E> = E extends "data"
  ? (chunk: T) => void
  : E extends "error"
    ? (err: Error) => void
    : E extends "close"
      ? (hadError?: boolean) => void
      : E extends "pause" | "resume" | "end" | "readable"
        ? () => void
        : (...args: any[]) => void;

// The listener a `data` registration holds: the stream's own chunk type where
// the listener takes one, and the listener as written where it does not. The
// second is an instance whose event is a name only known as the program runs,
// whose branch for `"data"` re-typing an `error` listener would be a
// conversion no value can make.
type DataListener<T, L> = L extends (chunk: infer C, ...rest: any[]) => void
  ? [T] extends [C] ? (chunk: T) => void : L
  : L;

export class Readable<T = any> extends Stream {
  static ReadableState = ReadableStateValue;
  declare _readableState: ReadableState<T>;

  constructor(options?: ReadableOptions<T>) {
    super(options);
    this._readableState = new ReadableState<T>(options, false);
    if (options) {
      if (typeof options.read === "function") this._read = options.read;
      if (typeof options.destroy === "function") this._destroy = options.destroy;
      if (typeof options.construct === "function") this._construct = options.construct;
      if (options.signal) addAbortSignal(options.signal, this);
    }
    if (typeof this._construct === "function") {
      construct(this, () => onReadableConstructed(this, this._readableState!));
    }
  }

  static from<S extends Iterable<any> | AsyncIterable<any> | string | Buffer>(iterable: S, opts?: ReadableOptions<ChunkOf<S>>): Readable<ChunkOf<S>> {
    return fromSource<S>(iterable, opts);
  }

  static toWeb(streamReadable: Stream): ReadableStream<Uint8Array> {
    return readableToWeb(streamReadable);
  }

  static fromWeb(readableStream: ReadableStream<Uint8Array>, options?: ReadableOptions<Uint8Array>): Readable<Uint8Array> {
    const reader = readableStream.getReader();
    return new Readable<Uint8Array>({
      ...options,
      read(): void {
        reader.read().then(
          (res) => {
            if (res.done) this.push(null);
            else this.push(Buffer.from(res.value));
          },
          (err) => {
            this.destroy(err as Error);
          },
        );
      },
      destroy(err: Error | null, cb: Callback): void {
        reader.cancel().then(() => cb(err), () => cb(err));
      },
    });
  }

  static _fromList(n: number, state: ReadableState): any {
    return fromList(n, state);
  }

  static wrap(src: Stream, options?: ReadableOptions): Readable {
    return new Readable({
      objectMode: true,
      ...options,
      destroy(err: Error | null, callback: Callback): void {
        destroyer(src, err);
        callback(err);
      },
    }).wrap(src);
  }

  override destroy(error?: Error | null, callback?: Callback): this {
    destroyStream(this, error, callback);
    return this;
  }

  _undestroy(): void {
    undestroy(this);
  }

  override _destroy(error: Error | null, callback: Callback): void {
    callback(error);
  }

  override _read(_size: number): void {
    throw methodNotImplemented("_read()");
  }

  async [Symbol.asyncDispose](): Promise<void> {
    let error: Error | null = null;
    if (!this.destroyed) {
      error = this.readableEnded ? null : new AbortError();
      this.destroy(error);
    }
    await new Promise<null>((resolve, reject) =>
      eos(this, (err?: Error | null) => (err && err !== error ? reject(err) : resolve(null))),
    );
  }

  /// Hand a chunk to the buffer, `null` for the end. `true` while the
  /// buffer is under the high-water mark, as `write` answers.
  override push(chunk: T | string | Uint8Array | null, encoding?: BufferEncoding): boolean {
    const state = this._readableState!;
    // `flowSync` is inside `_read` and wants one buffer kept on
    // `fastChunk`; a second push, a string, or the end goes to the buffer.
    if ((state.bits & kFastPush) !== 0 && encoding == null &&
        state.fastChunk == null && chunk instanceof Buffer && chunk.length > 0) {
      state.fastChunk = chunk;
      state.length = chunk.length;
      state.bits &= ~kReading;
      return chunk.length < state.highWaterMark;
    }
    if ((state.bits & kFastPush) !== 0) {
      state.bits &= ~kFastPush;
      if (state.fastChunk != null) {
        const first = state.fastChunk;
        state.fastChunk = null;
        state.length = 0;
        readableAddChunkPushByteMode(this, state, first, undefined);
      }
    }
    return (state.bits & kObjectMode) === 0
      ? readableAddChunkPushByteMode(this, state, chunk, encoding)
      : readableAddChunkPushObjectMode(this, state, chunk, encoding);
  }

  /// Put a chunk back at the front, which is what a parser that read too far
  /// does with what it did not use.
  unshift(chunk: T | string | Uint8Array | null, encoding?: BufferEncoding): boolean {
    const state = this._readableState!;
    return (state.bits & kObjectMode) === 0
      ? readableAddChunkUnshiftByteMode(this, state, chunk, encoding)
      : readableAddChunkUnshiftObjectMode(this, state, chunk);
  }

  isPaused(): boolean {
    const state = this._readableState!;
    return (state.bits & kPaused) !== 0 || (state.bits & (kHasFlowing | kFlowing)) === kHasFlowing;
  }

  setEncoding(enc: BufferEncoding): this {
    const state = this._readableState!;
    if (state.fastChunk != null) materializeFastChunk(state);
    const decoder = new StringDecoder(enc);
    state.decoder = decoder;
    // `setEncoding(null)` leaves the decoder's own, which is utf8.
    state.encoding = decoder.encoding as BufferEncoding;
    // What is already buffered is decoded now, as one string.
    let content = "";
    const existing = state.bufferOrNull();
    if (existing !== null) {
      for (const data of existing.slice(state.bufferIndex)) {
        content += decoder.write(data as Buffer);
      }
    }
    if ((state.bits & kEnded) !== 0) content += decoder.end();
    if (content !== "") {
      const buf = state.buffer;
      buf.length = 0;
      state.bufferIndex = 0;
      buf.push(content);
    } else {
      state.clearBuffer();
    }
    state.length = content.length;
    return this;
  }

  /// Take `n` bytes, or one object, or everything buffered when `n` is not
  /// given. `null` where there is not enough yet.
  override read(n?: number): T | null {
    // A nested `read` during `flowSync`'s `data` has to see the chunk read
    // ahead, which is null for every other read.
    if (this._readableState!.fastChunk != null) materializeFastChunk(this._readableState!);
    let size: number;
    if (n === undefined) size = NaN;
    else if (!Number.isInteger(n)) size = Number.parseInt(String(n), 10);
    else size = n;
    const state = this._readableState!;
    const nOrig = size;

    if (size > state.highWaterMark) state.highWaterMark = computeNewHighWaterMark(size);
    if (size !== 0) state.bits &= ~(kEmittedReadable | kEofReadablePending);

    // `read(0)` with a full buffer is a request for `readable` and nothing
    // else.
    const stateLength = state.length;
    if (size === 0 &&
        (state.bits & kNeedReadable) !== 0 &&
        ((state.highWaterMark !== 0 ? stateLength >= state.highWaterMark : stateLength > 0) ||
         (state.bits & kEnded) !== 0)) {
      if (stateLength === 0 && (state.bits & kEnded) !== 0) endReadable(this);
      else emitReadable(this);
      return null;
    }

    size = howMuchToRead(size, state);
    if (size === 0 && (state.bits & kEnded) !== 0) {
      if (state.length === 0) endReadable(this);
      return null;
    }

    // Whether `_read` runs is decided before the buffer is touched: a
    // synchronous `_read` may fill it, and then there is more to answer
    // with than there was.
    let doRead = (state.bits & kNeedReadable) !== 0;
    if (state.length === 0 || state.length - size < state.highWaterMark) doRead = true;
    if ((state.bits & (kReading | kEnded | kDestroyed | kErrored | kConstructed)) !== kConstructed) {
      doRead = false;
    } else if (doRead) {
      state.bits |= kReading | kSync;
      if (state.length === 0) state.bits |= kNeedReadable;
      try {
        this._read(state.highWaterMark);
      } catch (err) {
        errorOrDestroy(this, err as Error);
      }
      state.bits &= ~kSync;
      // A `_read` that pushed synchronously cleared `reading`, and what can
      // be answered is worked out again.
      if ((state.bits & kReading) === 0) size = howMuchToRead(nOrig, state);
    }

    let ret: any = null;
    if (size > 0) ret = fromList(size, state);

    if (ret === null) {
      state.bits |= state.length <= state.highWaterMark ? kNeedReadable : 0;
      size = 0;
    } else {
      state.length -= size;
      if ((state.bits & kMultiAwaitDrain) !== 0) (state.awaitDrainWriters as Set<Stream>).clear();
      else state.awaitDrainWriters = null;
    }

    if (state.length === 0) {
      // Nothing left, so the next push is one somebody wants to hear about.
      if ((state.bits & kEnded) === 0) state.bits |= kNeedReadable;
      // A read past the end ends it, next tick.
      if (nOrig !== size && (state.bits & kEnded) !== 0) endReadable(this);
    }

    if (ret !== null && (state.bits & (kErrorEmitted | kCloseEmitted)) === 0) {
      state.bits |= kDataEmitted;
      this.emit("data", ret as T);
    }
    return ret;
  }

  override pipe<D extends Stream>(dest: D, pipeOpts?: PipeOptions): D {
    return readablePipe(this, dest, pipeOpts);
  }

  unpipe(dest?: Stream): this {
    const state = this._readableState!;
    const unpipeInfo: UnpipeInfo = { hasUnpiped: false };
    const pipes = state.pipesOrNull();
    if (pipes === null || pipes.length === 0) return this;
    if (!dest) {
      state.clearPipes();
      state.pipeOnData = null;
      state.pipePause = null;
      this.pause();
      for (let i = 0; i < pipes.length; i++) {
        const info: UnpipeInfo = { hasUnpiped: false };
        pipes[i]!.emit("unpipe", this, info);
      }
      return this;
    }
    const index = pipes.indexOf(dest);
    if (index === -1) return this;
    pipes.splice(index, 1);
    state.pipeOnData = null;
    state.pipePause = null;
    if (pipes.length === 0) this.pause();
    dest.emit("unpipe", this, unpipeInfo);
    return this;
  }

  // A `data` listener is held at the stream's chunk type, whatever type the
  // program wrote it at, so every emit of a chunk finds it typed: the one a
  // `(chunk: Buffer)` listener on a `Readable<any>` is held as narrows the
  // chunk on the way in rather than making the name's listeners untyped.
  override on<E extends string | symbol, L extends ReadableListener<T, E>>(ev: E, fn: L): this {
    if (ev === "data") super.on("data", fn as unknown as DataListener<T, L>);
    else super.on(ev, fn);
    readableListenerAdded(this, ev);
    return this;
  }

  override addListener<E extends string | symbol, L extends ReadableListener<T, E>>(ev: E, fn: L): this {
    if (ev === "data") super.addListener("data", fn as unknown as DataListener<T, L>);
    else super.addListener(ev, fn);
    readableListenerAdded(this, ev);
    return this;
  }

  override prependListener<E extends string | symbol, L extends ReadableListener<T, E>>(ev: E, fn: L): this {
    if (ev === "data") super.prependListener("data", fn as unknown as DataListener<T, L>);
    else super.prependListener(ev, fn);
    return this;
  }

  override removeListener<E extends string | symbol, L extends ReadableListener<T, E>>(ev: E, fn: L): this {
    if (ev === "data") super.removeListener("data", fn as unknown as DataListener<T, L>);
    else super.removeListener(ev, fn);
    readableListenerRemoved(this, ev);
    return this;
  }

  override off<E extends string | symbol, L extends ReadableListener<T, E>>(ev: E, fn: L): this {
    if (ev === "data") super.removeListener("data", fn as unknown as DataListener<T, L>);
    else super.removeListener(ev, fn);
    readableListenerRemoved(this, ev);
    return this;
  }

  override removeAllListeners<E extends string | symbol>(ev?: E): this {
    super.removeAllListeners(ev);
    if (ev === "readable" || ev === undefined) {
      // After `readable` has been emitted and before any I/O, so a
      // `once("readable")` loop keeps working.
      process.nextTick(() => updateReadableListening(this));
    }
    return this;
  }

  override resume(): this {
    const state = this._readableState!;
    if ((state.bits & kDestroyed) !== 0) return this;
    if ((state.bits & kFlowing) === 0) {
      // Flowing only where nothing listens for `readable`, which still
      // wants the resume.
      state.bits |= kHasFlowing;
      if ((state.bits & kReadableListening) === 0) state.bits |= kFlowing;
      else state.bits &= ~kFlowing;
      resumeScheduled(this, state);
    }
    state.bits |= kHasPaused;
    state.bits &= ~kPaused;
    return this;
  }

  override pause(): this {
    const state = this._readableState!;
    if ((state.bits & kDestroyed) !== 0) return this;
    if ((state.bits & (kHasFlowing | kFlowing)) !== kHasFlowing) {
      state.bits |= kHasFlowing;
      state.bits &= ~kFlowing;
      this.emit("pause");
    }
    state.bits |= kHasPaused | kPaused;
    return this;
  }

  /// An old-style stream, one that only emits `data` and `end`, as the
  /// source of this one.
  wrap(stream: Stream): this {
    let paused = false;
    stream.on("data", (chunk: any) => {
      if (!this.push(chunk) && typeof stream.pause === "function") {
        paused = true;
        stream.pause!();
      }
    });
    stream.on("end", () => {
      this.push(null);
    });
    stream.on("error", (err: Error) => {
      errorOrDestroy(this, err);
    });
    stream.on("close", () => {
      this.destroy();
    });
    stream.on("destroy", () => {
      this.destroy();
    });
    this._read = () => {
      if (paused && typeof stream.resume === "function") {
        paused = false;
        stream.resume!();
      }
    };
    return this;
  }

  [Symbol.asyncIterator](): ReadableIterator<T> {
    return new ReadableIterator<T>(this, undefined);
  }

  iterator(options?: { destroyOnReturn?: boolean }): ReadableIterator<T> {
    if (options !== undefined && (typeof options !== "object" || options === null)) {
      throw invalidArgType("options", "Object", options);
    }
    return new ReadableIterator<T>(this, options);
  }

  async toArray(): Promise<T[]> {
    const out: T[] = [];
    for await (const chunk of this) {
      out.push(chunk);
    }
    return out;
  }

  async forEach(fn: (chunk: T) => void | Promise<void>): Promise<void> {
    if (typeof fn !== "function") throw invalidArgType("fn", "Function", fn);
    for await (const chunk of this) {
      await fn(chunk);
    }
  }

  async some(fn: (chunk: T) => boolean | Promise<boolean>): Promise<boolean> {
    if (typeof fn !== "function") throw invalidArgType("fn", "Function", fn);
    for await (const chunk of this) {
      if (await fn(chunk)) return true;
    }
    return false;
  }

  async every(fn: (chunk: T) => boolean | Promise<boolean>): Promise<boolean> {
    if (typeof fn !== "function") throw invalidArgType("fn", "Function", fn);
    for await (const chunk of this) {
      if (!(await fn(chunk))) return false;
    }
    return true;
  }

  async find(fn: (chunk: T) => boolean | Promise<boolean>): Promise<T | undefined> {
    if (typeof fn !== "function") throw invalidArgType("fn", "Function", fn);
    for await (const chunk of this) {
      if (await fn(chunk)) return chunk;
    }
    return undefined;
  }

  async reduce<U>(fn: (acc: U, chunk: T) => U | Promise<U>, initial?: U): Promise<U> {
    if (typeof fn !== "function") throw invalidArgType("fn", "Function", fn);
    let hasAcc = arguments.length >= 2;
    let acc = initial as U;
    for await (const chunk of this) {
      if (!hasAcc) {
        acc = chunk as unknown as U;
        hasAcc = true;
      } else {
        acc = await fn(acc, chunk);
      }
    }
    if (!hasAcc) {
      throw new TypeError("Reduce of empty stream with no initial value");
    }
    return acc;
  }

  map<U>(fn: (chunk: T) => U | Promise<U>): Readable<U> {
    if (typeof fn !== "function") throw invalidArgType("fn", "Function", fn);
    const self = this;
    async function* gen(): AsyncGenerator<U> {
      for await (const chunk of self) {
        yield await fn(chunk);
      }
    }
    return Readable.from(gen(), { objectMode: true });
  }

  filter(fn: (chunk: T) => boolean | Promise<boolean>): Readable<T> {
    if (typeof fn !== "function") throw invalidArgType("fn", "Function", fn);
    const self = this;
    async function* gen(): AsyncGenerator<T> {
      for await (const chunk of self) {
        if (await fn(chunk)) yield chunk;
      }
    }
    return Readable.from(gen(), { objectMode: true });
  }

  flatMap<U>(fn: (chunk: T) => U[] | Iterable<U> | AsyncIterable<U> | Promise<U[] | Iterable<U> | AsyncIterable<U>>): Readable<U> {
    if (typeof fn !== "function") throw invalidArgType("fn", "Function", fn);
    const self = this;
    async function* gen(): AsyncGenerator<U> {
      for await (const chunk of self) {
        const raw = fn(chunk);
        const mapped = raw instanceof Promise ? await raw : raw;
        if (Array.isArray(mapped)) {
          for (let i = 0; i < mapped.length; i++) {
            yield mapped[i]!;
          }
        } else if (mapped !== null && typeof mapped === "object") {
          for await (const item of mapped as AsyncIterable<U>) {
            yield item;
          }
        }
      }
    }
    return Readable.from(gen(), { objectMode: true });
  }

  take(limit: number): Readable<T> {
    if (typeof limit !== "number" || Number.isNaN(limit) || limit < 0) {
      throw outOfRange("limit", ">= 0", limit);
    }
    const self = this;
    async function* gen(): AsyncGenerator<T> {
      let remaining = limit;
      if (remaining <= 0) return;
      for await (const chunk of self) {
        yield chunk;
        remaining--;
        if (remaining <= 0) break;
      }
    }
    return Readable.from(gen(), { objectMode: true });
  }

  drop(limit: number): Readable<T> {
    if (typeof limit !== "number" || Number.isNaN(limit) || limit < 0) {
      throw outOfRange("limit", ">= 0", limit);
    }
    const self = this;
    async function* gen(): AsyncGenerator<T> {
      let skip = limit;
      for await (const chunk of self) {
        if (skip > 0) {
          skip--;
          continue;
        }
        yield chunk;
      }
    }
    return Readable.from(gen(), { objectMode: true });
  }

  compose(stream: any): Duplex {
    return compose(this, stream);
  }

  override get readable(): boolean {
    const r = this._readableState;
    // `false` here is a duplex whose readable side was turned off.
    return !!r && r.readable !== false && !r.destroyed && !r.errorEmitted && !r.endEmitted;
  }
  override set readable(val: boolean) {
    if (this._readableState) this._readableState.readable = !!val;
  }

  override get readableDidRead(): boolean {
    return this._readableState!.dataEmitted;
  }

  override get readableAborted(): boolean {
    const r = this._readableState!;
    return !!(r.readable !== false && (r.destroyed || r.errored) && !r.endEmitted);
  }

  get readableHighWaterMark(): number {
    return this._readableState!.highWaterMark;
  }

  get readableBuffer(): (Chunk<T> | null)[] {
    const state = this._readableState!;
    if (state.fastChunk == null) return state.buffer;
    const buf = state.bufferOrNull();
    if (buf === null || state.bufferIndex === buf.length) return [state.fastChunk];
    const out = buf.slice(state.bufferIndex);
    out.push(state.fastChunk);
    return out;
  }

  get readableFlowing(): boolean | null {
    return this._readableState!.flowing;
  }
  set readableFlowing(state: boolean | null) {
    if (this._readableState) this._readableState.flowing = state;
  }

  get readableLength(): number {
    return this._readableState!.length;
  }

  get readableObjectMode(): boolean {
    return this._readableState ? this._readableState.objectMode : false;
  }

  get readableEncoding(): BufferEncoding | null {
    return this._readableState ? this._readableState.encoding : null;
  }

  get errored(): Error | null {
    return this._readableState ? this._readableState.errored : null;
  }

  get closed(): boolean {
    return this._readableState ? this._readableState.closed : false;
  }

  override get destroyed(): boolean {
    return this._readableState ? this._readableState.destroyed : false;
  }
  set destroyed(value: boolean) {
    // Ignored before the state exists, and otherwise the program managing
    // `destroyed` itself, which node allows.
    if (!this._readableState) return;
    this._readableState.destroyed = value;
  }

  override get readableEnded(): boolean {
    return this._readableState ? this._readableState.endEmitted : false;
  }
}

function readableListenerAdded<T>(stream: Readable<T>, ev: string | symbol): void {
  const state = stream._readableState!;
  if (ev === "data") {
    state.bits |= kDataListening;
    // So a `resume` a few lines down may do nothing, which `once("readable")`
    // needs.
    state.bits |= stream.listenerCount("readable") > 0 ? kReadableListening : 0;
    // Flowing next tick unless the stream was paused explicitly.
    if ((state.bits & (kHasFlowing | kFlowing)) !== kHasFlowing) stream.resume();
  } else if (ev === "readable") {
    if ((state.bits & (kEndEmitted | kReadableListening)) === 0) {
      state.bits |= kReadableListening | kNeedReadable | kHasFlowing;
      state.bits &= ~(kFlowing | kEmittedReadable);
      if (state.length) {
        emitReadable(stream);
      } else {
        if ((state.bits & kEofReadablePending) !== 0) {
          // The `readable` the end owed was skipped because nobody was
          // listening then; this listener is owed it now.
          state.bits &= ~kEofReadablePending;
          emitReadable(stream);
        }
        if ((state.bits & kReading) === 0) process.nextTick(() => nReadingNextTick(stream));
      }
    }
  }
}

function readableListenerRemoved<T>(stream: Readable<T>, ev: string | symbol): void {
  const state = stream._readableState!;
  if (ev === "readable") {
    // After `readable` has been emitted and before any I/O, so a
    // `once("readable")` loop keeps working and a `resume` this tick does
    // nothing.
    process.nextTick(() => updateReadableListening(stream));
  } else if (ev === "data" && stream.listenerCount("data") === 0) {
    state.bits &= ~kDataListening;
  }
}

function updateReadableListening<T>(self: Readable<T>): void {
  const state = self._readableState!;
  if (self.listenerCount("readable") > 0) state.bits |= kReadableListening;
  else state.bits &= ~kReadableListening;
  if ((state.bits & (kHasPaused | kPaused | kResumeScheduled)) === (kHasPaused | kResumeScheduled)) {
    // Flowing has to be true now or the resume about to run does not flow.
    state.bits |= kHasFlowing | kFlowing;
  } else if ((state.bits & kDataListening) !== 0) {
    self.resume();
  } else if ((state.bits & kReadableListening) === 0) {
    state.bits &= ~(kHasFlowing | kFlowing);
  }
}

function nReadingNextTick<T>(self: Readable<T>): void {
  self.read(0);
}

function resumeScheduled<T>(stream: Readable<T>, state: ReadableState<T>): void {
  if ((state.bits & kResumeScheduled) === 0) {
    state.bits |= kResumeScheduled;
    process.nextTick(() => resume_(stream, state));
  }
}

function resume_<T>(stream: Readable<T>, state: ReadableState<T>): void {
  if ((state.bits & kReading) === 0) stream.read(0);
  state.bits &= ~kResumeScheduled;
  stream.emit("resume");
  flow(stream);
  if ((state.bits & (kFlowing | kReading)) === kFlowing) stream.read(0);
}

function isArrayBufferView(chunk: unknown): chunk is ArrayBufferView {
  return ArrayBuffer.isView(chunk);
}

function viewToBuffer(chunk: ArrayBufferView): Buffer {
  return Buffer.from(chunk.buffer as ArrayBuffer, chunk.byteOffset, chunk.byteLength);
}

function invalidChunk(chunk: unknown): NodeTypeError {
  return invalidArgType("chunk", ["string", "Buffer", "TypedArray", "DataView"], chunk);
}

function readableAddChunkUnshiftByteMode<T>(stream: Readable<T>, state: ReadableState<T>, chunk: T | string | Uint8Array | null | undefined, encoding: BufferEncoding | undefined): boolean {
  if (chunk === null) {
    state.bits &= ~kReading;
    onEofChunk(stream, state);
    return false;
  }
  let value: Buffer | string | undefined;
  if (typeof chunk === "string") {
    const enc = encoding || state.defaultEncoding;
    if (state.encoding !== enc) {
      // Unshifted into a stream that decodes, the string is kept in the
      // stream's own encoding.
      value = state.encoding ? Buffer.from(chunk, enc).toString(state.encoding) : Buffer.from(chunk, enc);
    } else {
      value = chunk;
    }
  } else if (chunk instanceof Buffer) {
    value = chunk as Buffer;
  } else if (chunk instanceof Uint8Array) {
    value = Buffer.from(chunk.buffer as ArrayBuffer, chunk.byteOffset, chunk.byteLength);
  } else if (ArrayBuffer.isView(chunk)) {
    value = viewToBuffer(chunk as unknown as ArrayBufferView);
  } else if (chunk !== undefined) {
    errorOrDestroy(stream, invalidChunk(chunk));
    return false;
  }
  if (!(value && value.length > 0)) return canPushMore(state);
  return readableAddChunkUnshiftValue(stream, state, value);
}

function readableAddChunkUnshiftObjectMode<T>(stream: Readable<T>, state: ReadableState<T>, chunk: T | string | Uint8Array | null): boolean {
  if (chunk === null) {
    state.bits &= ~kReading;
    onEofChunk(stream, state);
    return false;
  }
  return readableAddChunkUnshiftValue(stream, state, chunk as Chunk<T>);
}

function readableAddChunkUnshiftValue<T>(stream: Readable<T>, state: ReadableState<T>, chunk: Chunk<T>): boolean {
  if ((state.bits & kEndEmitted) !== 0) {
    errorOrDestroy(stream, new NodeError("ERR_STREAM_UNSHIFT_AFTER_END_EVENT", "stream.unshift() after end event"));
  } else if ((state.bits & (kDestroyed | kErrored)) !== 0) {
    return false;
  } else {
    addChunk(stream, state, chunk, true);
  }
  return canPushMore(state);
}

function readableAddChunkPushByteMode<T>(stream: Readable<T>, state: ReadableState<T>, chunk: T | string | Uint8Array | null | undefined, encoding: BufferEncoding | undefined | ""): boolean {
  if (chunk === null) {
    state.bits &= ~kReading;
    onEofChunk(stream, state);
    return false;
  }
  let value: Buffer | string | undefined;
  if (typeof chunk === "string") {
    const enc = encoding || state.defaultEncoding;
    if (state.encoding !== enc) {
      value = Buffer.from(chunk, enc);
      encoding = "";
    } else {
      value = chunk;
      encoding = enc;
    }
  } else if (chunk instanceof Buffer) {
    value = chunk as Buffer;
    encoding = "";
  } else if (chunk instanceof Uint8Array) {
    value = Buffer.from(chunk.buffer as ArrayBuffer, chunk.byteOffset, chunk.byteLength);
    encoding = "";
  } else if (ArrayBuffer.isView(chunk)) {
    value = viewToBuffer(chunk as unknown as ArrayBufferView);
    encoding = "";
  } else if (chunk !== undefined) {
    errorOrDestroy(stream, invalidChunk(chunk));
    return false;
  }
  if (!value || value.length <= 0) {
    state.bits &= ~kReading;
    maybeReadMore(stream, state);
    return canPushMore(state);
  }
  if ((state.bits & kEnded) !== 0) {
    errorOrDestroy(stream, new NodeError("ERR_STREAM_PUSH_AFTER_EOF", "stream.push() after EOF"));
    return false;
  }
  if ((state.bits & (kDestroyed | kErrored)) !== 0) return false;
  state.bits &= ~kReading;
  if ((state.bits & kDecoder) !== 0 && !encoding) {
    const decoded = state.decoderValue().write(value as Buffer);
    if (decoded.length === 0) {
      maybeReadMore(stream, state);
      return canPushMore(state);
    }
    value = decoded;
  }
  addChunk(stream, state, value, false);
  return canPushMore(state);
}

function readableAddChunkPushObjectMode<T>(stream: Readable<T>, state: ReadableState<T>, chunk: T | string | Uint8Array | null, encoding: BufferEncoding | undefined): boolean {
  if (chunk === null) {
    state.bits &= ~kReading;
    onEofChunk(stream, state);
    return false;
  }
  if ((state.bits & kEnded) !== 0) {
    errorOrDestroy(stream, new NodeError("ERR_STREAM_PUSH_AFTER_EOF", "stream.push() after EOF"));
    return false;
  }
  if ((state.bits & (kDestroyed | kErrored)) !== 0) return false;
  state.bits &= ~kReading;
  if ((state.bits & kDecoder) !== 0 && !encoding) {
    addChunk(stream, state, state.decoderValue().write(chunk as Uint8Array), false);
  } else {
    addChunk(stream, state, chunk as Chunk<T>, false);
  }
  return canPushMore(state);
}

function canPushMore(state: ReadableStateBase): boolean {
  // Room below the high-water mark, or nothing at all yet, which is what
  // keeps a mark of 0 moving.
  return (state.bits & kEnded) === 0 && (state.length < state.highWaterMark || state.length === 0);
}

// A byte-mode chunk's length, which is a buffer's or a decoded string's.
function byteLength<T>(chunk: Chunk<T>): number {
  return (chunk as Buffer | string).length;
}

export function _pushReadBuffer(stream: Readable<string | Buffer>, chunk: Buffer): number {
  const state = stream._readableState!;
  if ((state.bits & (kFastPush | kObjectMode | kEnded | kDestroyed | kErrored | kDecoder)) !== 0 || chunk.length <= 0) {
    return stream.push(chunk) ? 1 : 0;
  }
  state.bits &= ~kReading;
  if ((state.bits & (kFlowing | kSync | kDataListening)) === (kFlowing | kDataListening) && state.length === 0) {
    if ((state.bits & kMultiAwaitDrain) !== 0) (state.awaitDrainWriters as Set<Stream>).clear();
    else state.awaitDrainWriters = null;
    state.bits |= kDataEmitted;
    stream.emit("data", chunk);
    if (
      (state.bits & (kFlowing | kEnded | kDestroyed | kErrored | kConstructed | kReading)) === (kFlowing | kConstructed) &&
      state.length === 0
    ) {
      return 2;
    }
    maybeReadMore(stream, state);
    return canPushMore(state) ? 1 : 0;
  }
  state.length += chunk.length;
  state.buffer.push(chunk);
  if ((state.bits & kNeedReadable) !== 0) emitReadable(stream);
  maybeReadMore(stream, state);
  return canPushMore(state) ? 1 : 0;
}

export function _finishPushReadBuffer(stream: Readable<string | Buffer>, readerActive: boolean): boolean {
  const state = stream._readableState!;
  if (readerActive) {
    state.bits |= kReading | kNeedReadable;
    return true;
  }
  maybeReadMore(stream, state);
  return canPushMore(state);
}

function addChunk<T>(stream: Readable<T>, state: ReadableState<T>, chunk: Chunk<T>, addToFront: boolean): void {
  if ((state.bits & (kFlowing | kSync | kDataListening)) === (kFlowing | kDataListening) && state.length === 0) {
    // Cleared rather than remade, so several pipes do not make a set a chunk.
    if ((state.bits & kMultiAwaitDrain) !== 0) (state.awaitDrainWriters as Set<Stream>).clear();
    else state.awaitDrainWriters = null;
    state.bits |= kDataEmitted;
    stream.emit("data", chunk as T);
  } else {
    state.length += (state.bits & kObjectMode) !== 0 ? 1 : byteLength(chunk);
    const buf = state.buffer;
    if (addToFront) {
      if (state.bufferIndex > 0) buf[--state.bufferIndex] = chunk;
      else buf.unshift(chunk);
    } else {
      buf.push(chunk);
    }
    if ((state.bits & kNeedReadable) !== 0) emitReadable(stream);
  }
  maybeReadMore(stream, state);
}

// No mark above 1 GiB.
const MAX_HWM = 0x40000000;
function computeNewHighWaterMark(n: number): number {
  if (n > MAX_HWM) throw outOfRange("size", "<= 1GiB", n);
  // The next power of two, so the mark does not creep up a byte at a time.
  n--;
  n |= n >>> 1;
  n |= n >>> 2;
  n |= n >>> 4;
  n |= n >>> 8;
  n |= n >>> 16;
  n++;
  return n;
}

function howMuchToRead<T>(n: number, state: ReadableState<T>): number {
  if (n <= 0 || (state.length === 0 && (state.bits & kEnded) !== 0)) return 0;
  if ((state.bits & kObjectMode) !== 0) return 1;
  if (Number.isNaN(n)) {
    // One buffer at a time when nothing was asked for.
    if ((state.bits & kDecoder) === 0 && state.length) return byteLength(state.buffer[state.bufferIndex]!);
    if ((state.bits & kFlowing) !== 0 && state.length) return byteLength(state.buffer[state.bufferIndex]!);
    return state.length;
  }
  if (n <= state.length) return n;
  return (state.bits & kEnded) !== 0 ? state.length : 0;
}

function onEofChunk<T>(stream: Readable<T>, state: ReadableState<T>): void {
  if ((state.bits & kEnded) !== 0) return;
  const decoder = (state.bits & kDecoder) !== 0 ? state.decoderValue() : null;
  if (decoder) {
    const chunk = decoder.end();
    if (chunk?.length) {
      state.buffer.push(chunk);
      state.length += (state.bits & kObjectMode) !== 0 ? 1 : chunk.length;
    }
  }
  state.bits |= kEnded;
  if ((state.bits & kSync) !== 0) {
    // Inside a `read`, the `readable` waits a tick so the flow that `read`
    // starts does not emit into itself.
    if ((state.bits & (kFlowing | kNeedReadable)) !== 0 || stream.listenerCount("readable") > 0) {
      emitReadable(stream);
    } else {
      // Nobody is watching, so the emission is not scheduled at all: a
      // `readable` listener added later is owed it, and `read` and `resume`
      // reach the end themselves.
      state.bits |= kEofReadablePending;
    }
  } else {
    // Now, at the end: there are modules that rely on this being
    // synchronous.
    state.bits &= ~kNeedReadable;
    state.bits |= kEmittedReadable;
    emitReadable_(stream);
  }
}

// Never emitted right away in sync mode, where it could start another `read`
// and recurse.
function emitReadable<T>(stream: Readable<T>): void {
  const state = stream._readableState!;
  state.bits &= ~kNeedReadable;
  if ((state.bits & kEmittedReadable) === 0) {
    state.bits |= kEmittedReadable;
    process.nextTick(() => emitReadable_(stream));
  }
}

function emitReadable_<T>(stream: Readable<T>): void {
  const state = stream._readableState!;
  if ((state.bits & (kDestroyed | kErrored)) === 0 && (state.length || (state.bits & kEnded) !== 0)) {
    stream.emit("readable");
    state.bits &= ~kEmittedReadable;
  }
  // Another `readable` is owed where the stream is neither flowing nor
  // ended and is at or under its mark.
  state.bits |= (state.bits & (kFlowing | kEnded)) === 0 && state.length <= state.highWaterMark ? kNeedReadable : 0;
  flow(stream);
}

const pendingReadMoreStreams: (Stream | null)[] = [];
let pendingReadMoreHead = 0;
let pendingReadMoreScheduled = false;

function flushReadMore(): void {
  pendingReadMoreScheduled = false;
  try {
    while (pendingReadMoreHead < pendingReadMoreStreams.length) {
      const idx = pendingReadMoreHead++;
      const stream = pendingReadMoreStreams[idx];
      if (pendingReadMoreHead === pendingReadMoreStreams.length) {
        pendingReadMoreStreams.length = 0;
        pendingReadMoreHead = 0;
      } else {
        pendingReadMoreStreams[idx] = null;
      }
      if (stream != null) {
        const state = stream._readableState;
        if (state) maybeReadMore_(stream, state);
      }
    }
  } finally {
    if (pendingReadMoreHead < pendingReadMoreStreams.length) {
      if (!pendingReadMoreScheduled) {
        pendingReadMoreScheduled = true;
        process.nextTick(flushReadMore);
      }
    } else if (pendingReadMoreStreams.length !== 0) {
      pendingReadMoreStreams.length = 0;
      pendingReadMoreHead = 0;
    }
  }
}

function maybeReadMore(stream: Stream, state: ReadableStateBase): void {
  if ((state.bits & (kReadingMore | kReading | kConstructed)) === kConstructed) {
    state.bits |= kReadingMore;
    pendingReadMoreStreams.push(stream);
    if (!pendingReadMoreScheduled) {
      pendingReadMoreScheduled = true;
      process.nextTick(flushReadMore);
    }
  }
}

function maybeReadMore_(stream: Stream, state: ReadableStateBase): void {
  try {
    // Read ahead while the buffer is under its mark, or while flowing with
    // nothing buffered, which nothing else would restart; not once ended or
    // while a `_read` is still out.
    while ((state.bits & (kReading | kEnded)) === 0 &&
           (state.length < state.highWaterMark || ((state.bits & kFlowing) !== 0 && state.length === 0))) {
      const len = state.length;
      stream.read!(0);
      if (len === state.length) break;
    }
  } finally {
    state.bits &= ~kReadingMore;
  }
}

function readablePipe<T, D extends Stream>(src: Readable<T>, dest: D, pipeOpts?: PipeOptions): D {
  const state = src._readableState!;
  const pipes = state.pipes;
  if (pipes.length === 1) {
    if ((state.bits & kMultiAwaitDrain) === 0) {
      state.bits |= kMultiAwaitDrain;
      const one = state.awaitDrainWriters as Stream | null;
      state.awaitDrainWriters = new Set<Stream>(one ? [one] : []);
    }
  }
  pipes.push(dest);

  const doEnd = (!pipeOpts || pipeOpts.end !== false) && !isStdio(dest);

  function onunpipe(readable: Stream, unpipeInfo?: UnpipeInfo): void {
    if (readable === src) {
      if (unpipeInfo && unpipeInfo.hasUnpiped === false) {
        unpipeInfo.hasUnpiped = true;
        cleanup();
      }
    }
  }

  function onend(): void {
    dest.end!();
  }

  let ondrain: (() => void) | null = null;
  let cleanedUp = false;
  function cleanup(): void {
    dest.removeListener("close", onclose);
    dest.removeListener("finish", onfinish);
    if (ondrain) dest.removeListener("drain", ondrain);
    dest.removeListener("error", onerror);
    dest.removeListener("unpipe", onunpipe);
    src.removeListener("end", onend);
    src.removeListener("end", unpipe);
    src.removeListener("data", ondata);
    cleanedUp = true;
    // A destination still awaited for a drain would leave the source paused
    // for ever, so its drain is run now; it does nothing where this one was
    // not being waited for.
    if (ondrain && state.awaitDrainWriters) ondrain();
  }

  function pause(): void {
    // An unpipe during `dest.write()` that also returned false would leave
    // the source paused for good, so the destination is asked about first.
    if (!cleanedUp) {
      const curPipes = state.pipesOrNull();
      if (curPipes !== null && curPipes.length === 1 && curPipes[0] === dest) {
        state.awaitDrainWriters = dest;
        state.bits &= ~kMultiAwaitDrain;
      } else if (curPipes !== null && curPipes.length > 1 && curPipes.includes(dest)) {
        (state.awaitDrainWriters as Set<Stream>).add(dest);
      }
      src.pause();
    }
    if (!ondrain) {
      // Taken off when the pipe is, rather than added and removed per
      // drain, which is too slow.
      ondrain = pipeOnDrain(src, dest);
      dest.on("drain", ondrain);
    }
  }

  function ondata(chunk: any): void {
    try {
      const ret = dest.write!(chunk);
      if (ret === false) pause();
    } catch (error) {
      dest.destroy!(error as Error);
    }
  }

  // An error on the destination stops the pipe into it and is not
  // swallowed.
  function onerror(er: Error): void {
    unpipe();
    dest.removeListener("error", onerror);
    if (dest.listenerCount("error") === 0) {
      const s = dest._writableState ?? dest._readableState;
      if (s && !s.errorEmitted) {
        // The program emitted `error` on the stream itself.
        errorOrDestroy(dest, er);
      } else {
        dest.emit("error", er);
      }
    }
  }

  function onclose(): void {
    dest.removeListener("finish", onfinish);
    unpipe();
  }
  function onfinish(): void {
    dest.removeListener("close", onclose);
    unpipe();
  }
  function unpipe(): void {
    src.unpipe(dest);
  }

  // Only the one destination may skip `emit("data")`; a second one, or a
  // `data` listener of the program's, has to go through it.
  if (state.pipesCount === 1) {
    state.pipeOnData = ondata;
    state.pipePause = pause;
  } else {
    state.pipeOnData = null;
    state.pipePause = null;
  }

  const endFn = doEnd ? onend : unpipe;
  if ((state.bits & kEndEmitted) !== 0) process.nextTick(endFn);
  else src.once("end", endFn);

  dest.on("unpipe", onunpipe);
  // Ahead of the program's own, so this one runs first.
  dest.prependListener("error", onerror);
  dest.once("close", onclose);
  dest.once("finish", onfinish);
  dest.emit("pipe", src);
  src.on("data", ondata);

  // Flowing from here unless the destination is already full.
  if (dest.writableNeedDrain === true) {
    pause();
  } else if ((state.bits & kFlowing) === 0) {
    src.resume();
  }
  return dest;
}

function pipeOnDrain<T>(src: Readable<T>, dest: Stream): () => void {
  return function pipeOnDrainFunctionResult(): void {
    const state = src._readableState!;
    // Called directly from `cleanup` as well, so the destination is the one
    // closed over and not `this`.
    if (state.awaitDrainWriters === dest) {
      state.awaitDrainWriters = null;
    } else if ((state.bits & kMultiAwaitDrain) !== 0) {
      (state.awaitDrainWriters as Set<Stream>).delete(dest);
    }
    const waiting = state.awaitDrainWriters;
    if ((!waiting || (waiting instanceof Set && waiting.size === 0)) && (state.bits & kDataListening) !== 0) {
      src.resume();
    }
  };
}

function flow<T>(stream: Readable<T>): void {
  const state = stream._readableState!;
  // A byte-mode pipe spends most of each chunk in the `read` that takes one
  // buffered chunk and refills; `flowSync` keeps the order without either.
  if (flowSync(stream, state)) return;
  while ((state.bits & kFlowing) !== 0 && stream.read() !== null);
}

const kFastFlowNeed = kConstructed | kFlowing | kDataListening;
const kFastFlowBlock = kObjectMode | kDecoder | kEnded | kDestroyed | kErrored | kPaused | kReading | kSync;

// The pipe's `ondata` alone listening, which calls `dest.write`: emit and
// the general `write` checks are skipped for one buffer in that steady state.
function deliverFlowChunk<T>(stream: Readable<T>, state: ReadableState<T>, chunk: Buffer): void {
  const pipeOnData = state.pipeOnData;
  if (pipeOnData !== null && stream.listenerCount("data") === 1 && stream.listenerCount("data", pipeOnData) === 1) {
    const dest = state.pipesOrNull()![0]!;
    let ret: boolean | undefined;
    try {
      ret = dest._writableState?.writeBuffer?.(chunk);
    } catch (error) {
      dest.destroy!(error as Error);
      return;
    }
    if (ret === undefined) stream.emit("data", chunk as unknown as T);
    else if (ret === false && state.pipePause !== null) state.pipePause();
    return;
  }
  stream.emit("data", chunk as unknown as T);
}

// Whether this call owned the flowing loop, the fallback to `read` after
// the fast path stops included.
function flowSync<T>(stream: Readable<T>, state: ReadableState<T>): boolean {
  const bits = state.bits;
  if ((bits & kFastFlowNeed) !== kFastFlowNeed ||
      (bits & kFastFlowBlock) !== 0 ||
      !(state.highWaterMark > 0) ||
      state.fastChunk != null) {
    return false;
  }
  if (state.length !== 0) {
    const buf = state.bufferOrNull();
    const idx = state.bufferIndex;
    const chunk = buf !== null ? buf[idx] : undefined;
    // Only the one chunk `read(0)` or the read before left behind.
    if (buf === null || buf.length !== idx + 1 || chunk == null || !(chunk instanceof Buffer) || chunk.length !== state.length) return false;
    buf.length = 0;
    state.bufferIndex = 0;
    state.fastChunk = chunk;
  }
  while ((state.bits & kFlowing) !== 0) {
    const current = state.fastChunk;
    if (current == null) break;
    if ((state.bits & kFastFlowBlock) !== 0) break;
    // The next chunk's `_read` runs before this one's `data`, as `read`
    // orders them.
    state.fastChunk = null;
    state.length = 0;
    state.bits |= kReading | kSync | kFastPush;
    try {
      stream._read(state.highWaterMark);
    } catch (err) {
      state.bits &= ~(kSync | kFastPush);
      errorOrDestroy(stream, err as Error);
      break;
    }
    state.bits &= ~(kSync | kFastPush);
    if ((state.bits & (kErrorEmitted | kCloseEmitted)) === 0) {
      state.bits |= kDataEmitted;
      deliverFlowChunk(stream, state, current);
    }
    // A nested `read` moved `fastChunk` into the buffer and may have
    // refilled it.
    if (state.fastChunk == null && state.length !== 0) break;
  }
  if (state.fastChunk != null) materializeFastChunk(state);
  while ((state.bits & kFlowing) !== 0 && stream.read() !== null);
  return true;
}

// `fastChunk` at the head of the buffer, where `length` already counts it.
function materializeFastChunk<T>(state: ReadableState<T>): void {
  const chunk = state.fastChunk;
  if (chunk == null) return;
  state.fastChunk = null;
  const buf = state.buffer;
  if (state.bufferIndex > 0) buf[--state.bufferIndex] = chunk;
  else buf.unshift(chunk);
}

// Take `n` bytes off the front of the buffered chunks, whose lengths sum to
// `state.length`, which the caller updates afterwards.
function fromList<T>(n: number, state: ReadableState<T>): Chunk<T> | null {
  const stateLength = state.length;
  if (stateLength === 0) return null;
  let idx = state.bufferIndex;
  let ret: Chunk<T> | null;
  const buf = state.buffer;
  const len = buf.length;
  if ((state.bits & kObjectMode) !== 0) {
    ret = buf[idx]!;
    buf[idx++] = null;
  } else if (!n || n >= stateLength) {
    // All of it.
    if ((state.bits & kDecoder) !== 0) {
      let out = "";
      while (idx < len) {
        out += buf[idx] as string;
        buf[idx++] = null;
      }
      ret = out;
    } else if (len - idx === 0) {
      ret = Buffer.alloc(0);
    } else if (len - idx === 1) {
      ret = buf[idx]!;
      buf[idx++] = null;
    } else {
      const out = Buffer.allocUnsafe(stateLength);
      let i = 0;
      while (idx < len) {
        const data = buf[idx] as Buffer;
        out.set(data, i);
        i += data.length;
        buf[idx++] = null;
      }
      ret = out;
    }
  } else {
    const first = buf[idx] as Buffer | string;
    const firstLength = first.length;
    if (n < firstLength) {
      // `slice` reads the same for a buffer and a string.
      if (typeof first === "string") {
        ret = first.slice(0, n);
        buf[idx] = first.slice(n);
      } else {
        ret = first.slice(0, n);
        buf[idx] = first.slice(n);
      }
    } else if (n === firstLength) {
      ret = first;
      buf[idx++] = null;
    } else if ((state.bits & kDecoder) !== 0) {
      let out = "";
      while (idx < len) {
        const str = buf[idx] as string;
        const strLength = str.length;
        if (n > strLength) {
          out += str;
          n -= strLength;
          buf[idx++] = null;
        } else {
          if (n === strLength) {
            out += str;
            buf[idx++] = null;
          } else {
            out += str.slice(0, n);
            buf[idx] = str.slice(n);
          }
          break;
        }
      }
      ret = out;
    } else {
      const out = Buffer.allocUnsafe(n);
      const retLen = n;
      while (idx < len) {
        const data = buf[idx] as Buffer;
        const dataLength = data.length;
        if (n > dataLength) {
          out.set(data, retLen - n);
          n -= dataLength;
          buf[idx++] = null;
        } else {
          if (n === dataLength) {
            out.set(data, retLen - n);
            buf[idx++] = null;
          } else {
            out.set(Buffer.from(data.buffer as ArrayBuffer, data.byteOffset, n), retLen - n);
            buf[idx] = Buffer.from(data.buffer as ArrayBuffer, data.byteOffset + n, dataLength - n);
          }
          break;
        }
      }
      ret = out;
    }
  }
  if (idx === len) {
    buf.length = 0;
    state.bufferIndex = 0;
  } else if (idx > 1024) {
    buf.splice(0, idx);
    state.bufferIndex = 0;
  } else {
    state.bufferIndex = idx;
  }
  return ret;
}

function endReadable<T>(stream: Readable<T>): void {
  const state = stream._readableState!;
  if ((state.bits & (kEndEmitted | kEndScheduled)) === 0) {
    state.bits |= kEnded | kEndScheduled;
    process.nextTick(() => endReadableNT(state, stream));
  }
}

function endReadableNT<T>(state: ReadableState<T>, stream: Readable<T>): void {
  // The tick is running, so `endReadable` may schedule again: after an
  // `unshift` skipped the emission below, or after `_undestroy`.
  state.bits &= ~kEndScheduled;
  // An `unshift` may have put something back.
  if ((state.bits & (kErrored | kCloseEmitted | kEndEmitted)) === 0 && state.length === 0) {
    state.bits |= kEndEmitted;
    stream.emit("end");
    if (stream.writable && stream.allowHalfOpen === false) {
      process.nextTick(() => endWritableNT(stream));
    } else if (state.autoDestroy) {
      // A duplex waits for its writable side as well.
      const wState = stream._writableState;
      const autoDestroy = !wState || (wState.autoDestroy && (wState.finished || wState.writable === false));
      if (autoDestroy) stream.destroy();
    }
  }
}

function endWritableNT(stream: Stream): void {
  const writable = stream.writable && !stream.writableEnded && !stream.destroyed;
  if (writable) stream.end!();
}

interface IteratorRequest<T> {
  kind: 0 | 1 | 2;
  value: unknown;
  resolve: (result: IteratorResult<T, undefined>) => void;
  reject: (reason: unknown) => void;
}

/// What `for await (const chunk of readable)` steps: one chunk a request,
/// requests made while one is still out queued behind it in order.
export class ReadableIterator<T> {
  stream: Readable<T>;
  #options: { destroyOnReturn?: boolean } | undefined;
  #callback: () => void = nop;
  // `undefined` while active, `null` once ended cleanly, the error otherwise.
  #error: Error | null | undefined = undefined;
  #started = false;
  #completed = false;
  #inFlight = false;
  #queue: IteratorRequest<T>[] | null = null;
  #queueHead = 0;
  #draining = false;
  #cleanup: () => void = nop;
  #onReadable: () => void;

  constructor(stream: Readable<T>, options: { destroyOnReturn?: boolean } | undefined) {
    this.stream = stream;
    this.#options = options;
    this.#onReadable = () => {
      const callback = this.#callback;
      this.#callback = nop;
      callback();
    };
  }

  #wait(): Promise<void> {
    return new Promise<void>((resolve) => {
      this.#callback = resolve;
    });
  }

  #start(): void {
    this.#started = true;
    this.stream.on("readable", this.#onReadable);
    this.#cleanup = eos(this.stream, { writable: false }, (err?: Error | null) => {
      this.#error = err ? aggregateTwoErrors(this.#error, err) : null;
      const callback = this.#callback;
      this.#callback = nop;
      callback();
    });
  }

  // Done, and the stream destroyed or let go of.
  #finalize(): void {
    this.#completed = true;
    if ((this.#error || this.#options?.destroyOnReturn !== false) &&
        (this.#error === undefined || this.stream._readableState!.autoDestroy)) {
      destroyer(this.stream, null);
    } else {
      this.stream.off("readable", this.#onReadable);
      this.#cleanup();
    }
  }

  #settleError(err: unknown, reject: (reason: unknown) => void): void {
    this.#error = aggregateTwoErrors(this.#error, err as Error);
    this.#finalize();
    reject(this.#error);
  }

  #drain(): void {
    // A request settled synchronously comes back here; the guard keeps one
    // loop going rather than recursing per request.
    if (this.#draining) return;
    this.#draining = true;
    try {
      const queue = this.#queue!;
      while (!this.#inFlight && this.#queueHead < queue.length) {
        const req = queue[this.#queueHead++]!;
        if (req.kind === 0) this.#processNext(req.resolve, req.reject);
        else if (req.kind === 1) this.#processReturn(req.resolve);
        else this.#processThrow(req.value, req.reject);
      }
      if (this.#queueHead === queue.length) {
        queue.length = 0;
        this.#queueHead = 0;
      }
    } finally {
      this.#draining = false;
    }
  }

  #pump(resolve: (r: IteratorResult<T, undefined>) => void, reject: (reason: unknown) => void): void {
    const chunk = this.stream.destroyed ? null : this.stream.read();
    if (chunk !== null) {
      this.#inFlight = false;
      resolve({ done: false, value: chunk });
      if (this.#queue !== null) this.#drain();
    } else if (this.#error) {
      this.#inFlight = false;
      this.#settleError(this.#error, reject);
      if (this.#queue !== null) this.#drain();
    } else if (this.#error === null) {
      this.#inFlight = false;
      this.#finalize();
      resolve({ done: true, value: undefined });
      if (this.#queue !== null) this.#drain();
    } else {
      // Nothing buffered yet: wait for `readable` or the end, and again.
      this.#wait().then(() => this.#pump(resolve, reject));
    }
  }

  #processNext(resolve: (r: IteratorResult<T, undefined>) => void, reject: (reason: unknown) => void): void {
    if (this.#completed) {
      resolve({ done: true, value: undefined });
      return;
    }
    if (!this.#started) this.#start();
    this.#inFlight = true;
    this.#pump(resolve, reject);
  }

  #processReturn(resolve: (r: IteratorResult<T, undefined>) => void): void {
    if (!this.#completed) {
      if (this.#started) this.#finalize();
      // Never started: done, without touching the stream.
      else this.#completed = true;
    }
    resolve({ done: true, value: undefined });
  }

  #processThrow(err: unknown, reject: (reason: unknown) => void): void {
    if (this.#completed || !this.#started) {
      this.#completed = true;
      reject(err);
      return;
    }
    this.#settleError(err, reject);
  }

  #enqueue(kind: 0 | 1 | 2, value: unknown, resolve: (r: IteratorResult<T, undefined>) => void, reject: (reason: unknown) => void): void {
    this.#queue ??= [];
    this.#queue.push({ kind, value, resolve, reject });
  }

  next(): Promise<IteratorResult<T, undefined>> {
    if (!this.#inFlight && !this.#completed) {
      if (!this.#started) this.#start();
      // A chunk already buffered.
      const chunk = this.stream.destroyed ? null : this.stream.read();
      if (chunk !== null) return Promise.resolve<IteratorResult<T, undefined>>({ done: false, value: chunk });
      if (this.#error) {
        this.#finalize();
        return Promise.reject<IteratorResult<T, undefined>>(this.#error);
      }
      if (this.#error === null) {
        this.#finalize();
        return Promise.resolve<IteratorResult<T, undefined>>({ done: true, value: undefined });
      }
      this.#inFlight = true;
      return new Promise<IteratorResult<T, undefined>>((resolve, reject) => {
        this.#wait().then(() => this.#pump(resolve, reject));
      });
    }
    return new Promise<IteratorResult<T, undefined>>((resolve, reject) => {
      if (this.#inFlight) this.#enqueue(0, undefined, resolve, reject);
      else resolve({ done: true, value: undefined });
    });
  }

  return(_value?: unknown): Promise<IteratorResult<T, undefined>> {
    return new Promise<IteratorResult<T, undefined>>((resolve, reject) => {
      if (this.#inFlight) this.#enqueue(1, undefined, resolve, reject);
      else this.#processReturn(resolve);
    });
  }

  throw(err?: unknown): Promise<IteratorResult<T, undefined>> {
    return new Promise<IteratorResult<T, undefined>>((resolve, reject) => {
      if (this.#inFlight) this.#enqueue(2, err, resolve, reject);
      else this.#processThrow(err, reject);
    });
  }

  [Symbol.asyncIterator](): this {
    return this;
  }
}

// --------------------------------------------------------------- writable.js

const kWSync = 1 << 9;
const kFinalCalled = 1 << 10;
const kNeedDrain = 1 << 11;
const kEnding = 1 << 12;
const kFinished = 1 << 13;
const kDecodeStrings = 1 << 14;
const kWriting = 1 << 15;
const kBufferProcessing = 1 << 16;
const kPrefinished = 1 << 17;
const kAllBuffers = 1 << 18;
const kAllNoop = 1 << 19;
const kOnFinished = 1 << 20;
const kHasWritable = 1 << 21;
const kWritable = 1 << 22;
const kCorked = 1 << 23;
const kWDefaultUTF8Encoding = 1 << 24;
const kWriteCb = 1 << 25;
const kExpectWriteCb = 1 << 26;
const kAfterWriteTickInfo = 1 << 27;
const kAfterWritePending = 1 << 28;
const kBuffered = 1 << 29;
const kWEnded = 1 << 30;

export interface WriteChunk<W = any> {
  chunk: Chunk<W>;
  encoding: BufferEncoding;
}

export interface WriteRequest<W = any> {
  chunk: Chunk<W>;
  encoding: Encoding;
  callback: Callback;
}

interface AfterWriteTickInfo<W> {
  count: number;
  cb: Callback;
  stream: Stream;
  state: WritableState<W>;
}

/// The members a stream's writable side calls on it, at its chunk type: a
/// `Writable` and a `Duplex` are each one, and the state holds the stream
/// as this so a write reaches `_write` without the chunk turning `any`.
export interface WriteHooks<W> {
  _write(chunk: Chunk<W>, encoding: BufferEncoding, callback: Callback): void;
  _writev?(chunks: WriteChunk<W>[], callback: Callback): void;
  _final?(callback: Callback): void;
}

/// What node's `WritableState` holds that does not depend on the chunk type.
export class WritableStateBase {
  bits: number;
  highWaterMark: number;
  // Not a buffer this keeps, but how much is waiting to reach the socket or
  // the file underneath.
  length = 0;
  corked = 0;
  writelen = 0;
  pendingcb = 0;
  #errored: Error | null = null;
  #defaultEncoding: BufferEncoding = "utf8";
  #writecb: Callback = nop;
  #onFinished: Callback[] | null = null;

  constructor(options: StateOptions | undefined, isDuplex: boolean) {
    this.bits = kWSync | kConstructed | kEmitClose | kAutoDestroy;
    if (options?.objectMode) this.bits |= kObjectMode;
    if (isDuplex && options?.writableObjectMode) this.bits |= kObjectMode;
    // 0 is allowed, and means `write` answers false unless the write
    // completed on the spot.
    this.highWaterMark = options
      ? getHighWaterMark((this.bits & kObjectMode) !== 0, options, "writableHighWaterMark", isDuplex)
      : getDefaultHighWaterMark(false);
    if (!options || options.decodeStrings !== false) this.bits |= kDecodeStrings;
    if (options && options.emitClose === false) this.bits &= ~kEmitClose;
    if (options && options.autoDestroy === false) this.bits &= ~kAutoDestroy;
    const defaultEncoding = options ? options.defaultEncoding : null;
    if (defaultEncoding == null || defaultEncoding === "utf8" || defaultEncoding === "utf-8") {
      this.bits |= kWDefaultUTF8Encoding;
    } else if (Buffer.isEncoding(defaultEncoding)) {
      this.bits &= ~kWDefaultUTF8Encoding;
      this.#defaultEncoding = defaultEncoding;
    } else {
      throw unknownEncoding(defaultEncoding);
    }
  }

  #flag(bit: number): boolean {
    return (this.bits & bit) !== 0;
  }
  #set(bit: number, value: boolean): void {
    if (value) this.bits |= bit;
    else this.bits &= ~bit;
  }

  get objectMode(): boolean { return this.#flag(kObjectMode); }
  set objectMode(v: boolean) { this.#set(kObjectMode, v); }
  get finalCalled(): boolean { return this.#flag(kFinalCalled); }
  set finalCalled(v: boolean) { this.#set(kFinalCalled, v); }
  get needDrain(): boolean { return this.#flag(kNeedDrain); }
  set needDrain(v: boolean) { this.#set(kNeedDrain, v); }
  get ending(): boolean { return this.#flag(kEnding); }
  set ending(v: boolean) { this.#set(kEnding, v); }
  get ended(): boolean { return this.#flag(kWEnded); }
  set ended(v: boolean) { this.#set(kWEnded, v); }
  get finished(): boolean { return this.#flag(kFinished); }
  set finished(v: boolean) { this.#set(kFinished, v); }
  get destroyed(): boolean { return this.#flag(kDestroyed); }
  set destroyed(v: boolean) { this.#set(kDestroyed, v); }
  get decodeStrings(): boolean { return this.#flag(kDecodeStrings); }
  set decodeStrings(v: boolean) { this.#set(kDecodeStrings, v); }
  get writing(): boolean { return this.#flag(kWriting); }
  set writing(v: boolean) { this.#set(kWriting, v); }
  get sync(): boolean { return this.#flag(kWSync); }
  set sync(v: boolean) { this.#set(kWSync, v); }
  get bufferProcessing(): boolean { return this.#flag(kBufferProcessing); }
  set bufferProcessing(v: boolean) { this.#set(kBufferProcessing, v); }
  get constructed(): boolean { return this.#flag(kConstructed); }
  set constructed(v: boolean) { this.#set(kConstructed, v); }
  get prefinished(): boolean { return this.#flag(kPrefinished); }
  set prefinished(v: boolean) { this.#set(kPrefinished, v); }
  get errorEmitted(): boolean { return this.#flag(kErrorEmitted); }
  set errorEmitted(v: boolean) { this.#set(kErrorEmitted, v); }
  get emitClose(): boolean { return this.#flag(kEmitClose); }
  set emitClose(v: boolean) { this.#set(kEmitClose, v); }
  get autoDestroy(): boolean { return this.#flag(kAutoDestroy); }
  set autoDestroy(v: boolean) { this.#set(kAutoDestroy, v); }
  get closed(): boolean { return this.#flag(kClosed); }
  set closed(v: boolean) { this.#set(kClosed, v); }
  get closeEmitted(): boolean { return this.#flag(kCloseEmitted); }
  set closeEmitted(v: boolean) { this.#set(kCloseEmitted, v); }
  get allBuffers(): boolean { return this.#flag(kAllBuffers); }
  set allBuffers(v: boolean) { this.#set(kAllBuffers, v); }
  get allNoop(): boolean { return this.#flag(kAllNoop); }
  set allNoop(v: boolean) { this.#set(kAllNoop, v); }

  get errored(): Error | null {
    return (this.bits & kErrored) !== 0 ? this.#errored : null;
  }
  set errored(value: Error | null) {
    if (value) {
      this.#errored = value;
      this.bits |= kErrored;
    } else {
      this.bits &= ~kErrored;
    }
  }
  erroredValue(): Error | null {
    return this.#errored;
  }

  get writable(): boolean | undefined {
    return (this.bits & kHasWritable) !== 0 ? (this.bits & kWritable) !== 0 : undefined;
  }
  set writable(value: boolean | undefined) {
    if (value == null) {
      this.bits &= ~(kHasWritable | kWritable);
    } else if (value) {
      this.bits |= kHasWritable | kWritable;
    } else {
      this.bits |= kHasWritable;
      this.bits &= ~kWritable;
    }
  }

  get defaultEncoding(): BufferEncoding {
    return (this.bits & kWDefaultUTF8Encoding) !== 0 ? "utf8" : this.#defaultEncoding;
  }
  set defaultEncoding(value: BufferEncoding) {
    if (value === "utf8" || value === "utf-8") {
      this.bits |= kWDefaultUTF8Encoding;
    } else {
      this.bits &= ~kWDefaultUTF8Encoding;
      this.#defaultEncoding = value;
    }
  }

  get writecb(): Callback {
    return (this.bits & kWriteCb) !== 0 ? this.#writecb : nop;
  }
  set writecb(value: Callback | null) {
    this.#writecb = value ?? nop;
    if (value) this.bits |= kWriteCb;
    else this.bits &= ~kWriteCb;
  }
  writecbValue(): Callback {
    return this.#writecb;
  }

  onFinishedValue(): Callback[] | null {
    return this.#onFinished;
  }
  setOnFinishedValue(value: Callback[] | null): void {
    this.#onFinished = value;
  }

  // A pipe's steady state, a `Buffer` written straight to `_write`: the
  // state at the chunk type answers it, `undefined` where `write` has to.
  writeBuffer?(chunk: Buffer): boolean | undefined;
}

export class WritableState<W = any> extends WritableStateBase {
  hooks: WriteHooks<W>;
  // What `_write` is handed as its callback.
  onwrite: Callback;
  bufferedIndex = 0;
  #afterWriteTickInfo: AfterWriteTickInfo<W> | null = null;
  #buffered: (WriteRequest<W> | null)[] | null = null;

  constructor(
    options?: StateOptions,
    stream?: Stream,
    hooks?: WriteHooks<W> | boolean,
    isDuplex?: boolean,
  ) {
    const duplex = typeof isDuplex === "boolean"
      ? isDuplex
      : typeof hooks === "boolean"
        ? hooks
        : false;
    super(options, duplex);
    this.hooks = typeof hooks === "object" && hooks !== null
      ? hooks
      : {
          _write(_chunk: Chunk<W>, _encoding: BufferEncoding, callback: Callback): void {
            callback();
          },
        };
    this.onwrite = stream ? (er?: Error | null) => onwrite(stream, this, er) : nop;
    resetBuffer(this);
  }

  get afterWriteTickInfo(): AfterWriteTickInfo<W> | null {
    return (this.bits & kAfterWriteTickInfo) !== 0 ? this.#afterWriteTickInfo : null;
  }
  set afterWriteTickInfo(value: AfterWriteTickInfo<W> | null) {
    this.#afterWriteTickInfo = value;
    if (value) this.bits |= kAfterWriteTickInfo;
    else this.bits &= ~kAfterWriteTickInfo;
  }
  afterWriteTickInfoValue(): AfterWriteTickInfo<W> | null {
    return this.#afterWriteTickInfo;
  }

  get buffered(): (WriteRequest<W> | null)[] {
    return (this.bits & kBuffered) !== 0 ? this.#buffered! : [];
  }
  set buffered(value: (WriteRequest<W> | null)[] | null) {
    this.#buffered = value;
    if (value) this.bits |= kBuffered;
    else this.bits &= ~kBuffered;
  }
  bufferedValue(): (WriteRequest<W> | null)[] {
    return this.#buffered!;
  }
  setBufferedValue(value: (WriteRequest<W> | null)[] | null): void {
    this.#buffered = value;
  }

  getBuffer(): WriteRequest<W>[] {
    return (this.bits & kBuffered) === 0 ? [] : (this.buffered.slice(this.bufferedIndex) as WriteRequest<W>[]);
  }

  get bufferedRequestCount(): number {
    return (this.bits & kBuffered) === 0 ? 0 : this.#buffered!.length - this.bufferedIndex;
  }

  override writeBuffer(chunk: Buffer): boolean | undefined {
    if (this.length !== 0) return undefined;
    const bits = this.bits;
    if ((bits & kConstructed) === 0 || (bits & kWriteFlowBlock) !== 0) return undefined;
    const len = chunk.length;
    this.pendingcb++;
    this.length = len;
    this.writelen = len;
    this.bits = bits | kWriting | kWSync | kExpectWriteCb;
    this.hooks._write(chunk, "buffer" as BufferEncoding, this.onwrite);
    this.bits &= ~kWSync;
    const ret = this.length < this.highWaterMark || this.length === 0;
    if (!ret) this.bits |= kNeedDrain;
    return ret && (this.bits & (kDestroyed | kErrored)) === 0;
  }
}

class WritableStateValue extends WritableState<any> {
  constructor(
    options?: StateOptions,
    stream?: Stream,
    hooks?: WriteHooks<any> | boolean,
    isDuplex?: boolean,
  ) {
    super(options, stream, hooks, isDuplex);
  }
}

function resetBuffer<W>(state: WritableState<W>): void {
  state.setBufferedValue(null);
  state.bufferedIndex = 0;
  state.bits |= kAllBuffers | kAllNoop;
  state.bits &= ~kBuffered;
}

function onWritableConstructed<W>(stream: Stream, state: WritableState<W>): void {
  if ((state.bits & kWriting) === 0) clearBuffer(stream, state);
  if ((state.bits & kEnding) !== 0) finishMaybe(stream, state);
}

type WritableListener<E> = E extends "error"
  ? (err: Error) => void
  : E extends "pipe" | "unpipe"
    ? (src: Readable) => void
    : E extends "close" | "drain" | "finish" | "prefinish"
      ? () => void
      : (...args: any[]) => void;

export class Writable<T = any> extends Stream {
  static WritableState = WritableStateValue;
  declare _writableState: WritableState<T>;

  static toWeb(streamWritable: Stream): WritableStream<Uint8Array> {
    return writableToWeb(streamWritable);
  }

  static writeKnownBuffer(stream: Writable, chunk: Buffer): boolean | undefined {
    if (!stream || !stream._writableState) return undefined;
    const state = stream._writableState;
    if (state.length !== 0 || !Buffer.isBuffer(chunk)) return undefined;
    if (
      !state.constructed ||
      state.corked > 0 ||
      state.writing ||
      state.ending ||
      state.ended ||
      state.destroyed ||
      state.errored !== null
    ) {
      return undefined;
    }
    return stream.write(chunk);
  }

  static fromWeb(writableStream: WritableStream<Uint8Array>, options?: WritableOptions<Uint8Array>): Writable<Uint8Array> {
    const writer = writableStream.getWriter();
    return new Writable<Uint8Array>({
      ...options,
      write(chunk: any, _encoding: BufferEncoding, cb: Callback): void {
        const bytes: Uint8Array = chunk instanceof Uint8Array
          ? new Uint8Array(chunk.buffer as ArrayBuffer, chunk.byteOffset, chunk.byteLength)
          : new TextEncoder().encode(String(chunk));
        writer.write(bytes).then(() => cb(null), (err) => cb(err as Error));
      },
      final(cb: Callback): void {
        writer.close().then(() => cb(null), (err) => cb(err as Error));
      },
      destroy(err: Error | null, cb: Callback): void {
        if (err) writer.abort().then(() => cb(err), () => cb(err));
        else cb(null);
      },
    });
  }

  constructor(options?: WritableOptions<T>) {
    super(options);
    this._writableState = new WritableState<T>(options, this, this, false);
    if (options) {
      if (typeof options.write === "function") this._write = options.write;
      if (typeof options.writev === "function") this._writev = options.writev;
      if (typeof options.destroy === "function") this._destroy = options.destroy;
      if (typeof options.final === "function") this._final = options.final;
      if (typeof options.construct === "function") this._construct = options.construct;
      if (options.signal) addAbortSignal(options.signal, this);
    }
    if (typeof this._construct === "function") {
      construct(this, () => onWritableConstructed(this, this._writableState));
    }
  }

  // A program can pipe into a writable and never out of one.
  override pipe<D extends Stream>(_dest: D, _options?: PipeOptions): D {
    errorOrDestroy(this, new NodeError("ERR_STREAM_CANNOT_PIPE", "Cannot pipe, not readable"));
    return _dest;
  }

  _write(chunk: Chunk<T>, encoding: BufferEncoding, cb: Callback): void {
    writableDefaultWrite(this._writableState, chunk, encoding, cb);
  }

  _writev?(chunks: WriteChunk<T>[], callback: Callback): void;
  _final?(callback: Callback): void;

  override write(chunk: T | string | Uint8Array, encoding?: BufferEncoding | Callback | null, cb?: Callback): boolean {
    return writableWrite(this, this._writableState, chunk, encoding, cb);
  }

  cork(): void {
    writableCork(this._writableState);
  }

  uncork(): void {
    writableUncork(this, this._writableState);
  }

  setDefaultEncoding(encoding: BufferEncoding): this {
    writableSetDefaultEncoding(this._writableState, encoding);
    return this;
  }

  override end(chunk?: T | string | Uint8Array | Callback | null, encoding?: BufferEncoding | Callback | null, cb?: Callback): this {
    writableEnd(this, this._writableState, chunk, encoding, cb);
    return this;
  }

  override destroy(err?: Error | null, cb?: Callback): this {
    writableDestroy(this, this._writableState, err, cb);
    return this;
  }

  _undestroy(): void {
    undestroy(this);
  }

  override _destroy(err: Error | null, cb: Callback): void {
    cb(err);
  }

  async [Symbol.asyncDispose](): Promise<void> {
    let error: Error | null = null;
    if (!this.destroyed) {
      error = this.writableFinished ? null : new AbortError();
      this.destroy(error);
    }
    await new Promise<null>((resolve, reject) =>
      eos(this, (err?: Error | null) => (err && err.name !== "AbortError" ? reject(err) : resolve(null))),
    );
  }

  override on<E extends string | symbol, L extends WritableListener<E>>(ev: E, fn: L): this {
    super.on(ev, fn);
    return this;
  }

  override get closed(): boolean { return writableClosed(this); }
  override get destroyed(): boolean { return writableDestroyed(this); }
  set destroyed(value: boolean) { setWritableDestroyed(this, value); }
  override get writable(): boolean { return writableWritable(this); }
  override set writable(val: boolean) { setWritableWritable(this, val); }
  override get writableFinished(): boolean { return writableFinishedGet(this); }
  get writableObjectMode(): boolean { return writableObjectModeGet(this); }
  get writableBuffer(): WriteRequest<T>[] { return this._writableState.getBuffer(); }
  override get writableEnded(): boolean { return writableEndedGet(this); }
  override get writableNeedDrain(): boolean { return writableNeedDrainGet(this); }
  get writableHighWaterMark(): number { return this._writableState!.highWaterMark; }
  get writableCorked(): number { return this._writableState ? this._writableState.corked : 0; }
  get writableLength(): number { return this._writableState!.length; }
  get errored(): Error | null { return this._writableState ? this._writableState.errored : null; }
  get writableAborted(): boolean { return writableAbortedGet(this); }
}

// What `Writable` and `Duplex` both answer through, the way node copies
// `Writable.prototype`'s members onto `Duplex.prototype`.

function writableDefaultWrite<W>(state: WritableState<W>, chunk: Chunk<W>, encoding: BufferEncoding, cb: Callback): void {
  if (typeof state.hooks._writev === "function") state.hooks._writev?.([{ chunk, encoding }], cb);
  else throw methodNotImplemented("_write()");
}

function writableWrite<W>(stream: Stream, state: WritableState<W>, chunk: W | string | Uint8Array, encoding: BufferEncoding | Callback | null | undefined, cb: Callback | undefined): boolean {
  let enc: BufferEncoding | null | undefined;
  if (encoding != null && typeof encoding === "function") {
    cb = encoding;
    enc = null;
  } else {
    enc = encoding as BufferEncoding | null | undefined;
  }
  return _write(stream, state, chunk, enc, cb) === true;
}

function _write<W>(stream: Stream, state: WritableState<W>, input: W | string | Uint8Array, encoding: string | null | undefined, cb: Callback | undefined): boolean | Error {
  const callback: Callback = cb == null || typeof cb !== "function" ? nop : cb;
  if (input === null) throw new NodeTypeError("ERR_STREAM_NULL_VALUES", "May not write null values to stream");
  let enc: Encoding;
  let chunk: Chunk<W>;
  if ((state.bits & kObjectMode) === 0) {
    if (!encoding) {
      enc = (state.bits & kWDefaultUTF8Encoding) !== 0 ? "utf8" : state.defaultEncoding;
    } else if (encoding !== "utf8" && encoding !== "latin1" && encoding !== "buffer" && !Buffer.isEncoding(encoding)) {
      throw unknownEncoding(encoding);
    } else {
      enc = encoding as Encoding;
    }
    if (typeof input === "string") {
      if (enc === "buffer") throw unknownEncoding(enc);
      if ((state.bits & kDecodeStrings) !== 0) {
        chunk = Buffer.from(input, enc);
        enc = "buffer";
      } else {
        chunk = input;
      }
    } else if (input instanceof Buffer) {
      chunk = input as Buffer;
      enc = "buffer";
    } else if (input instanceof Uint8Array) {
      chunk = Buffer.from(input.buffer as ArrayBuffer, input.byteOffset, input.byteLength);
      enc = "buffer";
    } else if (ArrayBuffer.isView(input)) {
      chunk = viewToBuffer(input as unknown as ArrayBufferView);
      enc = "buffer";
    } else {
      throw invalidChunk(input);
    }
  } else {
    chunk = input as Chunk<W>;
    enc = (encoding || state.defaultEncoding) as Encoding;
  }
  let err: Error | undefined;
  if ((state.bits & kEnding) !== 0) err = new NodeError("ERR_STREAM_WRITE_AFTER_END", "write after end");
  else if ((state.bits & kDestroyed) !== 0) err = new NodeError("ERR_STREAM_DESTROYED", "Cannot call write after a stream was destroyed");
  if (err) {
    const e = err;
    process.nextTick(() => callback(e));
    errorOrDestroy(stream, e, true);
    return e;
  }
  state.pendingcb++;
  return writeOrBuffer(state, chunk, enc, callback);
}

function writableCork(state: WritableStateBase): void {
  state.bits |= kCorked;
  state.corked++;
}

function writableUncork<W>(stream: Stream, state: WritableState<W>): void {
  if (state.corked) {
    state.corked--;
    if (!state.corked) state.bits &= ~kCorked;
    if ((state.bits & kWriting) === 0) clearBuffer(stream, state);
  }
}

function writableSetDefaultEncoding(state: WritableStateBase, encoding: BufferEncoding): void {
  // node's encoding parser wants lower case.
  const lowered = typeof encoding === "string" ? (encoding.toLowerCase() as BufferEncoding) : encoding;
  if (!Buffer.isEncoding(lowered)) throw unknownEncoding(lowered);
  state.defaultEncoding = lowered;
}

// Queued behind the write in progress, or written now. `false` where the
// caller should wait for `drain`.
function writeOrBuffer<W>(state: WritableState<W>, chunk: Chunk<W>, encoding: Encoding, callback: Callback): boolean {
  const len: number = (state.bits & kObjectMode) !== 0 ? 1 : byteLength(chunk);
  state.length += len;
  if ((state.bits & (kWriting | kErrored | kCorked | kConstructed)) !== kConstructed) {
    if ((state.bits & kBuffered) === 0) {
      state.bits |= kBuffered;
      state.setBufferedValue([]);
    }
    state.bufferedValue().push({ chunk, encoding, callback });
    if ((state.bits & kAllBuffers) !== 0 && encoding !== "buffer") state.bits &= ~kAllBuffers;
    if ((state.bits & kAllNoop) !== 0 && callback !== nop) state.bits &= ~kAllNoop;
  } else {
    state.writelen = len;
    if (callback !== nop) state.writecb = callback;
    state.bits |= kWriting | kWSync | kExpectWriteCb;
    state.hooks._write(chunk, encoding as BufferEncoding, state.onwrite);
    state.bits &= ~kWSync;
  }
  const ret = state.length < state.highWaterMark || state.length === 0;
  if (!ret) state.bits |= kNeedDrain;
  // False once errored or destroyed, which breaks a `while (s.write(x))`.
  return ret && (state.bits & (kDestroyed | kErrored)) === 0;
}

// A flowing pipe's steady state into a byte-mode writable: one buffer,
// nothing queued, no callback of the program's. `undefined` where the
// caller has to use `write` instead, and otherwise what `write` answers.
const kWriteFlowBlock = kObjectMode | kDestroyed | kErrored | kWSync |
  kEnding | kFinished | kWriting | kCorked | kBuffered | kWEnded |
  kNeedDrain | kWriteCb | kExpectWriteCb | kBufferProcessing |
  kFinalCalled | kPrefinished | kOnFinished | kErrorEmitted;


function doWrite<W>(state: WritableState<W>, writev: boolean, len: number, chunks: WriteChunk<W>[] | null, chunk: Chunk<W> | null, encoding: Encoding, cb: Callback): void {
  state.writelen = len;
  if (cb !== nop) state.writecb = cb;
  state.bits |= kWriting | kWSync | kExpectWriteCb;
  if ((state.bits & kDestroyed) !== 0) {
    state.onwrite(new NodeError("ERR_STREAM_DESTROYED", "Cannot call write after a stream was destroyed"));
  } else if (writev) {
    state.hooks._writev?.(chunks!, state.onwrite);
  } else {
    state.hooks._write(chunk!, encoding as BufferEncoding, state.onwrite);
  }
  state.bits &= ~kWSync;
}

function onwriteError<W>(stream: Stream, state: WritableState<W>, er: Error, cb: Callback): void {
  --state.pendingcb;
  cb(er);
  // Every buffered callback hears of it even without autoDestroy; `er`
  // is about one write, not those.
  errorBuffer(state);
  // The error follows the callback.
  errorOrDestroy(stream, er);
}

function onwrite<W>(stream: Stream, state: WritableState<W>, er: Error | null | undefined): void {
  if ((state.bits & kExpectWriteCb) === 0) {
    errorOrDestroy(stream, multipleCallback());
    return;
  }
  const sync = (state.bits & kWSync) !== 0;
  const cb = (state.bits & kWriteCb) !== 0 ? state.writecbValue() : nop;
  state.writecb = null;
  state.bits &= ~(kWriting | kExpectWriteCb);
  state.length -= state.writelen;
  state.writelen = 0;
  if (er) {
    if ((state.bits & kErrored) === 0) state.errored = er;
    // A duplex's readable side hears of it too.
    if (stream._readableState && !stream._readableState.errored) stream._readableState.errored = er;
    const e = er;
    if (sync) process.nextTick(() => onwriteError(stream, state, e, cb));
    else onwriteError(stream, state, e, cb);
  } else {
    if ((state.bits & kBuffered) !== 0) clearBuffer(stream, state);
    if (sync) {
      const needDrain = (state.bits & kNeedDrain) !== 0 && state.length === 0;
      const needTick = needDrain || (state.bits & kDestroyed) !== 0 || cb !== nop;
      // The same callback every write is common, and counted rather than
      // ticked once each.
      if (cb === nop) {
        if ((state.bits & kAfterWritePending) === 0 && needTick) {
          process.nextTick(() => afterWrite(stream, state, 1, cb));
          state.bits |= kAfterWritePending;
        } else {
          state.pendingcb--;
          if ((state.bits & kEnding) !== 0) finishMaybe(stream, state, true);
        }
      } else if ((state.bits & kAfterWriteTickInfo) !== 0 && state.afterWriteTickInfoValue()!.cb === cb) {
        state.afterWriteTickInfoValue()!.count++;
      } else if (needTick) {
        const info: AfterWriteTickInfo<W> = { count: 1, cb, stream, state };
        state.afterWriteTickInfo = info;
        process.nextTick(() => afterWriteTick(info));
        state.bits |= kAfterWritePending | kAfterWriteTickInfo;
      } else {
        state.pendingcb--;
        if ((state.bits & kEnding) !== 0) finishMaybe(stream, state, true);
      }
    } else {
      afterWrite(stream, state, 1, cb);
    }
  }
}

function afterWriteTick<W>(info: AfterWriteTickInfo<W>): void {
  info.state.bits &= ~kAfterWriteTickInfo;
  info.state.afterWriteTickInfo = null;
  afterWrite(info.stream, info.state, info.count, info.cb);
}

function afterWrite<W>(stream: Stream, state: WritableState<W>, count: number, cb: Callback): void {
  state.bits &= ~kAfterWritePending;
  const needDrain = (state.bits & (kEnding | kNeedDrain | kDestroyed)) === kNeedDrain && state.length === 0;
  if (needDrain) {
    state.bits &= ~kNeedDrain;
    stream.emit("drain");
  }
  while (count-- > 0) {
    state.pendingcb--;
    cb(null);
  }
  if ((state.bits & kDestroyed) !== 0) errorBuffer(state);
  if ((state.bits & kEnding) !== 0) finishMaybe(stream, state, true);
}

// Every callback still waiting, told of the error.
function errorBuffer<W>(state: WritableState<W>): void {
  if ((state.bits & kWriting) !== 0) return;
  if ((state.bits & kBuffered) !== 0) {
    const buffered = state.bufferedValue();
    for (let n = state.bufferedIndex; n < buffered.length; ++n) {
      const req = buffered[n]!;
      const len: number = (state.bits & kObjectMode) !== 0 ? 1 : byteLength(req.chunk);
      state.length -= len;
      req.callback(state.errored ?? new NodeError("ERR_STREAM_DESTROYED", "Cannot call write after a stream was destroyed"));
    }
  }
  callFinishedCallbacks(state, state.errored ?? new NodeError("ERR_STREAM_DESTROYED", "Cannot call end after a stream was destroyed"));
  resetBuffer(state);
}

// What was queued, written now.
function clearBuffer<W>(stream: Stream, state: WritableState<W>): void {
  if ((state.bits & (kDestroyed | kBufferProcessing | kCorked | kBuffered | kConstructed)) !== (kBuffered | kConstructed)) {
    return;
  }
  const objectMode = (state.bits & kObjectMode) !== 0;
  const buffered = state.bufferedValue();
  const bufferedIndex = state.bufferedIndex;
  const bufferedLength = buffered.length - bufferedIndex;
  if (!bufferedLength) return;
  let i = bufferedIndex;
  state.bits |= kBufferProcessing;
  if (bufferedLength > 1 && typeof state.hooks._writev === "function") {
    state.pendingcb -= bufferedLength - 1;
    const from = i;
    const callback: Callback = (state.bits & kAllNoop) !== 0 ? nop : (err?: Error | null) => {
      for (let n = from; n < buffered.length; ++n) buffered[n]!.callback(err);
    };
    // A copy where `callback` above still reads `buffered`, which `doWrite`
    // mutates.
    const chunks: WriteChunk<W>[] = [];
    for (let n = i; n < buffered.length; ++n) {
      const req = buffered[n]!;
      chunks.push({ chunk: req.chunk, encoding: req.encoding as BufferEncoding });
    }
    doWrite(state, true, state.length, chunks, null, "buffer", callback);
    resetBuffer(state);
  } else {
    do {
      const req = buffered[i]!;
      buffered[i++] = null;
      const len: number = objectMode ? 1 : byteLength(req.chunk);
      doWrite(state, false, len, null, req.chunk, req.encoding, req.callback);
    } while (i < buffered.length && (state.bits & kWriting) === 0);
    if (i === buffered.length) {
      resetBuffer(state);
    } else if (i > 256 && i * 2 >= buffered.length) {
      buffered.splice(0, i);
      state.bufferedIndex = 0;
    } else {
      state.bufferedIndex = i;
    }
  }
  state.bits &= ~kBufferProcessing;
}

function writableEnd<W>(stream: Stream, state: WritableState<W>, chunk: W | string | Uint8Array | Callback | null | undefined, encoding: BufferEncoding | Callback | null | undefined, cb: Callback | undefined): void {
  let enc: BufferEncoding | null | undefined;
  if (typeof chunk === "function") {
    cb = chunk as Callback;
    chunk = null;
    enc = null;
  } else if (typeof encoding === "function") {
    cb = encoding;
    enc = null;
  } else {
    enc = encoding;
  }
  let err: Error | undefined;
  if (chunk != null) {
    const ret = _write(stream, state, chunk as W | string | Uint8Array, enc, undefined);
    if (ret instanceof Error) err = ret;
  }
  // `end` uncorks all the way.
  if ((state.bits & kCorked) !== 0) {
    state.corked = 1;
    writableUncork(stream, state);
  }
  if (err) {
    // Nothing more.
  } else if ((state.bits & (kEnding | kErrored)) === 0) {
    // Forgiving of a second `end`: the program usually cannot tell whether
    // one is owed, and failing hard over it is worse than the mistake.
    state.bits |= kEnding;
    finishMaybe(stream, state, true);
    state.bits |= kWEnded;
  } else if ((state.bits & kFinished) !== 0) {
    err = new NodeError("ERR_STREAM_ALREADY_FINISHED", "Cannot call end after a stream was finished");
  } else if ((state.bits & kDestroyed) !== 0) {
    err = new NodeError("ERR_STREAM_DESTROYED", "Cannot call end after a stream was destroyed");
  }
  if (typeof cb === "function") {
    const callback = cb;
    if (err) {
      const e = err;
      process.nextTick(() => callback(e));
    } else if ((state.bits & kErrored) !== 0) {
      const e = state.erroredValue();
      process.nextTick(() => callback(e));
    } else if ((state.bits & kFinished) !== 0) {
      process.nextTick(() => callback(null));
    } else {
      state.bits |= kOnFinished;
      let pending = state.onFinishedValue();
      if (pending === null) {
        pending = [];
        state.setOnFinishedValue(pending);
      }
      pending.push(callback);
    }
  }
}

function needFinish(state: WritableStateBase): boolean {
  // Ending and constructed, and none of destroyed, finished, writing, an
  // error emitted or close emitted, errored or buffered.
  return (state.bits & (
    kEnding | kDestroyed | kConstructed | kFinished | kWriting |
    kErrorEmitted | kCloseEmitted | kErrored | kBuffered
  )) === (kEnding | kConstructed) && state.length === 0;
}

function onFinish<W>(stream: Stream, state: WritableState<W>, err?: Error | null): void {
  if ((state.bits & kPrefinished) !== 0) {
    errorOrDestroy(stream, err ?? multipleCallback());
    return;
  }
  state.pendingcb--;
  if (err) {
    callFinishedCallbacks(state, err);
    errorOrDestroy(stream, err, (state.bits & kWSync) !== 0);
  } else if (needFinish(state)) {
    state.bits |= kPrefinished;
    stream.emit("prefinish");
    // Some streams assume `finish` comes after `_final`'s callback in a
    // later tick, so `sync` is not asked here.
    state.pendingcb++;
    process.nextTick(() => finish(stream, state));
  }
}

function prefinish<W>(stream: Stream, state: WritableState<W>): void {
  if ((state.bits & (kPrefinished | kFinalCalled)) !== 0) return;
  if (typeof state.hooks._final === "function" && (state.bits & kDestroyed) === 0) {
    state.bits |= kFinalCalled | kWSync;
    state.pendingcb++;
    try {
      state.hooks._final?.((err?: Error | null) => onFinish(stream, state, err));
    } catch (err) {
      onFinish(stream, state, err as Error);
    }
    state.bits &= ~kWSync;
  } else {
    state.bits |= kFinalCalled | kPrefinished;
    stream.emit("prefinish");
  }
}

function finishMaybe<W>(stream: Stream, state: WritableState<W>, sync?: boolean): void {
  if (needFinish(state)) {
    prefinish(stream, state);
    if (state.pendingcb === 0) {
      if (sync) {
        state.pendingcb++;
        process.nextTick(() => {
          if (needFinish(state)) finish(stream, state);
          else state.pendingcb--;
        });
      } else if (needFinish(state)) {
        state.pendingcb++;
        finish(stream, state);
      }
    }
  }
}

function finish<W>(stream: Stream, state: WritableState<W>): void {
  state.pendingcb--;
  state.bits |= kFinished;
  callFinishedCallbacks(state, null);
  stream.emit("finish");
  if ((state.bits & kAutoDestroy) !== 0) {
    // A duplex waits for its readable side as well, which may never end if
    // it was turned off.
    const rState = stream._readableState;
    const autoDestroy = !rState || (rState.autoDestroy && (rState.endEmitted || rState.readable === false));
    if (autoDestroy) stream.destroy!();
  }
}

function callFinishedCallbacks(state: WritableStateBase, err: Error | null): void {
  if ((state.bits & kOnFinished) === 0) return;
  const callbacks = state.onFinishedValue()!;
  state.setOnFinishedValue(null);
  state.bits &= ~kOnFinished;
  for (let i = 0; i < callbacks.length; i++) callbacks[i]!(err);
}

function writableDestroy<W>(stream: Stream, state: WritableState<W>, err: Error | null | undefined, cb: Callback | undefined): void {
  // The callbacks still waiting.
  if ((state.bits & (kBuffered | kOnFinished)) !== 0 && (state.bits & kDestroyed) === 0) {
    process.nextTick(() => errorBuffer(state));
  }
  destroyStream(stream, err, cb);
}

function writableClosed(stream: Stream): boolean {
  return stream._writableState ? (stream._writableState.bits & kClosed) !== 0 : false;
}
function writableDestroyed(stream: Stream): boolean {
  return stream._writableState ? (stream._writableState.bits & kDestroyed) !== 0 : false;
}
function setWritableDestroyed(stream: Stream, value: boolean): void {
  // The program managing `destroyed` itself, which node allows.
  if (!stream._writableState) return;
  if (value) stream._writableState.bits |= kDestroyed;
  else stream._writableState.bits &= ~kDestroyed;
}
function writableWritable(stream: Stream): boolean {
  const w = stream._writableState;
  // `false` here is a duplex whose writable side was turned off.
  return !!w && w.writable !== false && (w.bits & (kEnding | kWEnded | kDestroyed | kErrored)) === 0;
}
function setWritableWritable(stream: Stream, val: boolean): void {
  if (stream._writableState) stream._writableState.writable = !!val;
}
function writableFinishedGet(stream: Stream): boolean {
  const state = stream._writableState;
  return state ? (state.bits & kFinished) !== 0 : false;
}
function writableObjectModeGet(stream: Stream): boolean {
  const state = stream._writableState;
  return state ? (state.bits & kObjectMode) !== 0 : false;
}
function writableEndedGet(stream: Stream): boolean {
  const state = stream._writableState;
  return state ? (state.bits & kEnding) !== 0 : false;
}
function writableNeedDrainGet(stream: Stream): boolean {
  const state = stream._writableState;
  return state ? (state.bits & (kDestroyed | kEnding | kNeedDrain)) === kNeedDrain : false;
}
function writableAbortedGet(stream: Stream): boolean {
  const state = stream._writableState!;
  return (state.bits & (kHasWritable | kWritable)) !== kHasWritable &&
    (state.bits & (kDestroyed | kErrored)) !== 0 &&
    (state.bits & kFinished) === 0;
}

// ----------------------------------------------------------------- duplex.js

/// Both sides, each with its own state. node makes one by giving `Readable`'s
/// prototype `Writable`'s members; here the members are the same functions
/// both classes answer through.
export class Duplex<R = any, W = any> extends Readable<R> {
  declare _writableState: WritableState<W>;
  #allowHalfOpen: boolean;

  constructor(options?: DuplexOptions<R, W>) {
    super(undefined);
    this._readableState = new ReadableState<R>(options, true);
    this._writableState = new WritableState<W>(options, this, this, true);
    if (options) {
      this.#allowHalfOpen = options.allowHalfOpen !== false;
      if (options.readable === false) {
        this._readableState.readable = false;
        this._readableState.ended = true;
        this._readableState.endEmitted = true;
      }
      if (options.writable === false) {
        this._writableState.writable = false;
        this._writableState.ending = true;
        this._writableState.ended = true;
        this._writableState.finished = true;
      }
      if (typeof options.read === "function") this._read = options.read;
      if (typeof options.write === "function") this._write = options.write;
      if (typeof options.writev === "function") this._writev = options.writev;
      if (typeof options.destroy === "function") this._destroy = options.destroy;
      if (typeof options.final === "function") this._final = options.final;
      if (typeof options.construct === "function") this._construct = options.construct;
      if (options.signal) addAbortSignal(options.signal, this);
    } else {
      this.#allowHalfOpen = true;
    }
    if (typeof this._construct === "function") {
      construct(this, () => {
        onReadableConstructed(this, this._readableState!);
        onWritableConstructed(this, this._writableState);
      });
    }
  }

  static from(body: any): Duplex {
    return duplexify(body);
  }

  static fromWeb(pair: { readable: ReadableStream<Uint8Array>; writable: WritableStream<Uint8Array> }, options?: DuplexOptions): Duplex {
    const r = Readable.fromWeb(pair.readable);
    const w = Writable.fromWeb(pair.writable);
    const d = new Duplex({
      ...options,
      read(): void {
        r.resume();
      },
      write(chunk: any, enc: BufferEncoding, cb: Callback): void {
        w.write(chunk, enc, cb);
      },
      final(cb: Callback): void {
        w.end(() => cb(null));
      },
      destroy(err: Error | null, cb: Callback): void {
        r.destroy(err);
        w.destroy(err);
        cb(err);
      },
    });
    r.on("data", (chunk: any) => {
      if (!d.push(chunk)) r.pause();
    });
    r.on("end", () => d.push(null));
    r.on("error", (err: Error) => d.destroy(err));
    w.on("error", (err: Error) => d.destroy(err));
    return d;
  }

  override get allowHalfOpen(): boolean {
    return this.#allowHalfOpen;
  }
  override set allowHalfOpen(value: boolean) {
    this.#allowHalfOpen = value;
  }

  _write(chunk: Chunk<W>, encoding: BufferEncoding, cb: Callback): void {
    writableDefaultWrite(this._writableState, chunk, encoding, cb);
  }

  _writev?(chunks: WriteChunk<W>[], callback: Callback): void;
  _final?(callback: Callback): void;

  override write(chunk: W | string | Uint8Array, encoding?: BufferEncoding | Callback | null, cb?: Callback): boolean {
    return writableWrite(this, this._writableState, chunk, encoding, cb);
  }

  cork(): void {
    writableCork(this._writableState);
  }

  uncork(): void {
    writableUncork(this, this._writableState);
  }

  setDefaultEncoding(encoding: BufferEncoding): this {
    writableSetDefaultEncoding(this._writableState, encoding);
    return this;
  }

  override end(chunk?: W | string | Uint8Array | Callback | null, encoding?: BufferEncoding | Callback | null, cb?: Callback): this {
    writableEnd(this, this._writableState, chunk, encoding, cb);
    return this;
  }

  // The writable side's, which also errors the buffered writes.
  override destroy(err?: Error | null, cb?: Callback): this {
    writableDestroy(this, this._writableState, err, cb);
    return this;
  }

  override get writable(): boolean { return writableWritable(this); }
  override set writable(val: boolean) { setWritableWritable(this, val); }
  get writableHighWaterMark(): number { return this._writableState!.highWaterMark; }
  get writableObjectMode(): boolean { return writableObjectModeGet(this); }
  get writableBuffer(): WriteRequest<W>[] { return this._writableState.getBuffer(); }
  get writableLength(): number { return this._writableState!.length; }
  override get writableFinished(): boolean { return writableFinishedGet(this); }
  get writableCorked(): number { return this._writableState ? this._writableState.corked : 0; }
  override get writableEnded(): boolean { return writableEndedGet(this); }
  override get writableNeedDrain(): boolean { return writableNeedDrainGet(this); }
  get writableAborted(): boolean { return writableAbortedGet(this); }

  override get destroyed(): boolean {
    if (this._readableState === undefined || this._writableState === undefined) return false;
    return this._readableState.destroyed && this._writableState.destroyed;
  }
  override set destroyed(value: boolean) {
    if (this._readableState && this._writableState) {
      this._readableState.destroyed = value;
      this._writableState.destroyed = value;
    }
  }
}

// -------------------------------------------------------------- transform.js

/// A duplex whose output is computed from its input: a write goes through
/// `_transform`, and what it pushes is read from the other side.
export class Transform<R = any, W = any> extends Duplex<R, W> {
  #callback: (() => void) | null = null;
  // Whether `_final` ran as this class's own, which is how node tells
  // whether `prefinish` still owes the flush.
  #finalRan = false;

  constructor(options?: TransformOptions<R, W>) {
    // Buffering on both sides would hold twice the mark, so a readable mark
    // of 0 turns the writable one off too.
    let opts: TransformOptions<R, W> | undefined = options;
    const readableHighWaterMark = options ? getHighWaterMark(!!(options.objectMode || options.readableObjectMode), options, "readableHighWaterMark", true) : null;
    if (options && readableHighWaterMark === 0) {
      opts = {
        ...options,
        highWaterMark: undefined,
        readableHighWaterMark,
        writableHighWaterMark: options.writableHighWaterMark || 0,
      };
    }
    super(opts);
    // `_read` is this class's own and does what `Readable` waits for
    // before the first one, so the sync guard comes off.
    this._readableState!.sync = false;
    if (opts) {
      if (typeof opts.transform === "function") this._transform = opts.transform;
      if (typeof opts.flush === "function") this._flush = opts.flush;
    }
    // When the writable side finishes, flush. On `prefinish` rather than in
    // `_final`, because there are transforms that implement `_final`
    // instead of `_flush`, or both.
    this.on("prefinish", () => {
      if (!this.#finalRan && !this.destroyed) transformFinal(this, null);
    });
  }

  _flush?(callback: TransformCallback): void;

  _transform(_chunk: Chunk<W>, _encoding: BufferEncoding, _callback: TransformCallback): void {
    throw methodNotImplemented("_transform()");
  }

  override _final(cb: Callback): void {
    this.#finalRan = true;
    transformFinal(this, cb);
  }

  // What node's per-write closure captures, held here instead: the writable
  // side hands `_write` one chunk at a time, so one write is ever waiting on
  // `_transform`'s callback, and that callback is made once.
  #writeCallback: Callback = nop;
  #lengthAtWrite = 0;
  #transformed: TransformCallback | null = null;

  #onTransformed(): TransformCallback {
    if (this.#transformed === null) {
      this.#transformed = (err?: Error | null, val?: any): void => {
        const callback = this.#writeCallback;
        const rState = this._readableState!;
        const wState = this._writableState!;
        if (err) {
          callback(err);
          return;
        }
        if (val != null) this.push(val);
        if (rState.ended) {
          // After `push(null)` the callback waits for the new state to land.
          process.nextTick(callback);
        } else if (wState.ended || this.#lengthAtWrite === rState.length || rState.length < rState.highWaterMark) {
          callback();
        } else {
          this.#callback = callback;
        }
      };
    }
    return this.#transformed;
  }

  override _write(chunk: Chunk<W>, encoding: BufferEncoding, callback: Callback): void {
    this.#lengthAtWrite = this._readableState!.length;
    this.#writeCallback = callback;
    this._transform(chunk, encoding, this.#onTransformed());
  }

  override _read(_size: number): void {
    if (this.#callback) {
      const callback = this.#callback;
      this.#callback = null;
      callback();
    }
  }
}

function transformFinal<R, W>(stream: Transform<R, W>, cb: Callback | null): void {
  if (typeof stream._flush === "function" && !stream.destroyed) {
    stream._flush!((er?: Error | null, data?: any) => {
      if (er) {
        if (cb) cb(er);
        else stream.destroy(er);
        return;
      }
      if (data != null) stream.push(data);
      stream.push(null);
      if (cb) cb();
    });
  } else {
    stream.push(null);
    if (cb) cb();
  }
}

export class PassThrough<T = any> extends Transform<T, T> {
  constructor(options?: TransformOptions<T, T>) {
    super(options);
  }

  override _transform(chunk: Chunk<T>, _encoding: BufferEncoding, cb: TransformCallback): void {
    cb(null, chunk);
  }
}

// ------------------------------------------------------- webstreams/adapters.js

// The web streams here carry bytes, with a mark counted in chunks and no
// reason handed to a `cancel` or an `abort`, which is the narrower surface
// `crates/ferrits/src/api/stream.rs` builds; a `Buffer` crosses as the
// `Uint8Array` it is, copied off the pool, and a string as its UTF-8.
function webBytes(chunk: unknown): Uint8Array {
  if (chunk instanceof Uint8Array) return new Uint8Array(chunk);
  if (typeof chunk === "string") return new Uint8Array(Buffer.from(chunk));
  throw invalidArgType("chunk", ["Buffer", "Uint8Array", "string"], chunk);
}

function readableToWeb(streamReadable: Stream): ReadableStream<Uint8Array> {
  if (streamReadable._readableState === undefined) {
    throw invalidArgType("streamReadable", "stream.Readable", streamReadable);
  }
  let controller: ReadableStreamDefaultController<Uint8Array> | undefined;
  let wasCanceled = false;
  const readable = isReadable(streamReadable);
  const readableStream = new ReadableStream<Uint8Array>({
    start(c: ReadableStreamDefaultController<Uint8Array>): void {
      controller = c;
    },
    pull(): void {
      if (readable) streamReadable.resume!();
    },
    cancel(): void {
      wasCanceled = true;
      destroyer(streamReadable, null);
    },
  }, { highWaterMark: 1 });
  let cleanup: () => void = nop;
  cleanup = eos(streamReadable, { writable: false }, (error?: Error | null) => {
    cleanup();
    streamReadable.on("error", nop);
    if (wasCanceled) return;
    wasCanceled = true;
    if (error) controller!.error(error);
    else controller!.close();
  });
  if (wasCanceled) {
    cleanup();
  } else if (readable) {
    streamReadable.pause!();
    streamReadable.on("data", (chunk: unknown) => {
      if (wasCanceled) return;
      controller!.enqueue(webBytes(chunk));
      if ((controller!.desiredSize ?? 0) <= 0) streamReadable.pause!();
    });
  }
  return readableStream;
}

function writableToWeb(streamWritable: Stream): WritableStream<Uint8Array> {
  if (isDestroyed(streamWritable) || !isWritable(streamWritable)) {
    const closedStream = new WritableStream<Uint8Array>({ write(): void {} });
    closedStream.close();
    return closedStream;
  }
  let controller: WritableStreamDefaultController | undefined;
  let backpressure: PromiseWithResolvers<void> | undefined;
  let closed: PromiseWithResolvers<void> | undefined;
  const cleanup = eos(streamWritable, (error?: Error | null) => {
    cleanup();
    streamWritable.on("error", nop);
    if (error != null) {
      backpressure?.reject(error);
      if (closed !== undefined) {
        closed.reject(error);
        closed = undefined;
      }
      controller?.error(error);
      controller = undefined;
      return;
    }
    if (closed !== undefined) {
      closed.resolve(undefined);
      closed = undefined;
      return;
    }
    controller?.error(new AbortError());
    controller = undefined;
  });
  streamWritable.on("drain", () => {
    backpressure?.resolve(undefined);
  });
  return new WritableStream<Uint8Array>({
    start(c: WritableStreamDefaultController): void {
      controller = c;
    },
    write(chunk: Uint8Array): Promise<void> {
      const needDrain = streamWritable.writableNeedDrain === true;
      if (needDrain || !streamWritable.write!(Buffer.from(chunk.buffer as ArrayBuffer, chunk.byteOffset, chunk.byteLength))) {
        const waiting = Promise.withResolvers<void>();
        backpressure = waiting;
        if (streamWritable.writableNeedDrain !== true) waiting.resolve(undefined);
        return waiting.promise.finally(() => {
          backpressure = undefined;
        });
      }
      return Promise.resolve();
    },
    abort(): void {
      destroyer(streamWritable, null);
    },
    close(): Promise<void> {
      if (closed === undefined && streamWritable.writableEnded !== true) {
        const ending = Promise.withResolvers<void>();
        closed = ending;
        streamWritable.end!();
        return ending.promise;
      }
      controller = undefined;
      return Promise.resolve();
    },
  }, { highWaterMark: 1 });
}

// ------------------------------------------------------------------- from.js

function nullValues(): NodeTypeError {
  return new NodeTypeError("ERR_STREAM_NULL_VALUES", "May not write null values to stream");
}

type ChunkOf<S> = S extends string | Buffer ? S : S extends AsyncIterable<infer U> ? U : S extends Iterable<infer U> ? U : never;

function fromSource<S>(iterable: S, opts?: ReadableOptions<any>): Readable<ChunkOf<S>> {
  if (typeof iterable === "string" || iterable instanceof Buffer) {
    const whole = iterable;
    return new Readable<ChunkOf<S>>({
      objectMode: true,
      ...opts,
      read(): void {
        this.push(whole as unknown as ChunkOf<S>);
        this.push(null);
      },
    });
  } else if (Array.isArray(iterable)) {
    return fromArray<ChunkOf<S>>(iterable as ChunkOf<S>[], opts);
  } else if (Symbol.asyncIterator in iterable) {
    return fromAsync<ChunkOf<S>>((iterable as AsyncIterable<ChunkOf<S>>)[Symbol.asyncIterator](), opts);
  } else if (Symbol.iterator in iterable) {
    return fromSync<ChunkOf<S>>((iterable as Iterable<ChunkOf<S>>)[Symbol.iterator](), opts);
  } else {
    throw invalidArgType("iterable", ["Iterable"], iterable);
  }
}

function fromReadable<T>(opts: ReadableOptions<any> | undefined, close: (error: Error | null | undefined) => Promise<void>): Readable<T> {
  const readable = new Readable<T>({ objectMode: true, highWaterMark: 1, ...opts });
  readable._destroy = function (error: Error | null, cb: Callback): void {
    // What `Readable`'s own `_destroy` does, then the iterator closed.
    const combined = error;
    close(combined).then(
      // A tick, in case `cb` throws.
      () => process.nextTick(() => cb(combined)),
      (closeError: unknown) => process.nextTick(() => cb(aggregateTwoErrors(combined, closeError as Error))),
    );
  };
  return readable;
}

// An array's iterator walks it by index, live, and has neither `return` nor
// `throw` for `close` to call, so the walk is the index itself.
function fromArray<T>(items: T[], opts?: ReadableOptions<any>): Readable<T> {
  let reading = false;
  let at = 0;
  const readable = fromReadable<T>(opts, async (): Promise<void> => {});
  readable._read = function (): void {
    if (reading) return;
    reading = true;
    for (;;) {
      try {
        if (at >= items.length) {
          readable.push(null);
          return;
        }
        const value = items[at++]!;
        if (value === null) {
          reading = false;
          throw nullValues();
        }
        if (readable.push(value)) continue;
        reading = false;
      } catch (err) {
        readable.destroy(err as Error);
      }
      break;
    }
  };
  return readable;
}

function fromSync<T>(iterator: Iterator<T>, opts?: ReadableOptions<any>): Readable<T> {
  // Guards `_read` against running before the last step finished.
  let reading = false;
  async function close(error: Error | null | undefined): Promise<void> {
    const hadError = error !== undefined && error !== null;
    if (hadError && typeof iterator.throw === "function") {
      const { done } = iterator.throw!(error);
      if (done) return;
    }
    if (typeof iterator.return === "function") iterator.return!();
  }
  const readable = fromReadable<T>(opts, close);
  readable._read = function (): void {
    if (reading) return;
    reading = true;
    for (;;) {
      try {
        const { value, done } = iterator.next();
        if (done) {
          readable.push(null);
          return;
        }
        if (value === null) {
          reading = false;
          throw nullValues();
        }
        if (readable.push(value as T)) continue;
        reading = false;
      } catch (err) {
        readable.destroy(err as Error);
      }
      break;
    }
  };
  return readable;
}

function fromAsync<T>(iterator: AsyncIterator<T>, opts?: ReadableOptions<any>): Readable<T> {
  let reading = false;
  async function close(error: Error | null | undefined): Promise<void> {
    const hadError = error !== undefined && error !== null;
    if (hadError && typeof iterator.throw === "function") {
      const { done } = await iterator.throw!(error);
      if (done) return;
    }
    if (typeof iterator.return === "function") await iterator.return!(undefined);
  }
  const readable = fromReadable<T>(opts, close);
  async function nextAsync(): Promise<void> {
    for (;;) {
      try {
        const { value, done } = await iterator.next();
        if (done) {
          readable.push(null);
          return;
        }
        if (value === null) {
          reading = false;
          throw nullValues();
        }
        if (readable.push(value as T)) continue;
        reading = false;
      } catch (err) {
        readable.destroy(err as Error);
      }
      break;
    }
  }
  readable._read = function (): void {
    if (reading) return;
    reading = true;
    nextAsync();
  };
  return readable;
}

// --------------------------------------------------------------- pipeline.js

export type PipelineCallback = (err: Error | null | undefined, value?: unknown) => void;

type PipelineArg = Stream | readonly Stream[] | PipelineCallback;

function popCallback(args: PipelineArg[]): PipelineCallback {
  const last = args[args.length - 1];
  if (typeof last !== "function") throw invalidArgType("streams[stream.length - 1]", "function", last);
  args.pop();
  return last;
}

function pipelineStreams(args: PipelineArg[]): Stream[] {
  const first = args[0];
  if (args.length === 1 && Array.isArray(first)) return [...(first as readonly Stream[])];
  const out: Stream[] = [];
  for (let i = 0; i < args.length; i++) {
    const s = args[i];
    if (!(s instanceof Stream)) throw invalidArgType(`streams[${i}]`, ["Stream"], s);
    out.push(s);
  }
  return out;
}

/// `pipeline(source, ...transforms, destination, callback)`, over streams:
/// each piped into the next, every one destroyed when any fails, and the
/// callback once, with the first error.
export function pipeline<D extends Stream>(source: Stream, destination: D, callback: PipelineCallback): D;
export function pipeline<D extends Stream>(source: Stream, t1: Stream, destination: D, callback: PipelineCallback): D;
export function pipeline<D extends Stream>(source: Stream, t1: Stream, t2: Stream, destination: D, callback: PipelineCallback): D;
export function pipeline<D extends Stream>(source: Stream, t1: Stream, t2: Stream, t3: Stream, destination: D, callback: PipelineCallback): D;
export function pipeline<D extends Stream>(source: Stream, t1: Stream, t2: Stream, t3: Stream, t4: Stream, destination: D, callback: PipelineCallback): D;
export function pipeline(streams: readonly Stream[], callback: PipelineCallback): Stream;
export function pipeline(...args: PipelineArg[]): Stream {
  const callback = popCallback(args);
  return pipelineImpl(pipelineStreams(args), callback, undefined);
}

function pipelineImpl(streams: Stream[], callback: PipelineCallback, opts: { signal?: AbortSignal; end?: boolean } | undefined): Stream {
  if (streams.length < 2) throw new NodeTypeError("ERR_MISSING_ARGS", 'The "streams" argument must be specified');
  const ac = new AbortController();
  const outerSignal = opts?.signal;
  // Listeners on a readable last stream, which outlive the pipeline
  // otherwise.
  const lastStreamCleanup: (() => void)[] = [];
  if (outerSignal !== undefined && !(outerSignal instanceof AbortSignal)) {
    throw invalidArgType("options.signal", "AbortSignal", outerSignal);
  }
  function abort(): void {
    finishImpl(new AbortError(undefined, { cause: outerSignal?.reason }), false);
  }
  if (outerSignal) outerSignal.addEventListener("abort", abort, { once: true });

  let error: Error | null | undefined;
  const destroys: ((err: Error | null | undefined) => void)[] = [];
  let finishCount = 0;
  let called = false;

  function finish(err?: Error | null): void {
    finishImpl(err, --finishCount === 0);
  }
  function finishOnlyHandleError(err?: Error | null): void {
    finishImpl(err, false);
  }
  function finishImpl(err: Error | null | undefined, final: boolean): void {
    if (err && (!error || (error as NodeError).code === "ERR_STREAM_PREMATURE_CLOSE" || error.name === "AbortError")) {
      error = err;
    }
    if (!error && !final) return;
    while (destroys.length) destroys.shift()!(error);
    if (outerSignal) outerSignal.removeEventListener("abort", abort);
    ac.abort();
    if (final) {
      if (!error) lastStreamCleanup.forEach((fn) => fn());
      const e = error;
      if (!called) {
        called = true;
        process.nextTick(() => callback(e, undefined));
      }
    }
  }

  let ret: Stream = streams[0]!;
  for (let i = 0; i < streams.length; i++) {
    const stream = streams[i]!;
    const reading = i < streams.length - 1;
    const writing = i > 0;
    const next = i + 1 < streams.length ? streams[i + 1]! : null;
    const end = reading || opts?.end !== false;
    const isLastStream = i === streams.length - 1;
    if (next !== null && (next.closed || next.destroyed)) {
      throw new NodeError("ERR_STREAM_UNABLE_TO_PIPE", "Cannot pipe to a closed or destroyed stream");
    }
    if (end) {
      const { destroy, cleanup } = pipelineDestroyer(stream, reading, writing);
      destroys.push(destroy);
      if (isReadable(stream) && isLastStream) lastStreamCleanup.push(cleanup);
    }
    // An error after the pipe has done its work still reaches the callback.
    const onError = (err: Error): void => {
      if (err && err.name !== "AbortError" && (err as NodeError).code !== "ERR_STREAM_PREMATURE_CLOSE") {
        finishOnlyHandleError(err);
      }
    };
    stream.on("error", onError);
    if (isReadable(stream) && isLastStream) {
      lastStreamCleanup.push(() => {
        stream.removeListener("error", onError);
      });
    }
    if (i === 0) {
      ret = stream;
    } else {
      if (!isReadableNodeStream(ret)) {
        throw invalidArgType("val", ["Readable", "Iterable", "AsyncIterable", "ReadableStream", "TransformStream"], ret);
      }
      finishCount += 2;
      const cleanup = pipelinePipe(ret, stream, finish, finishOnlyHandleError, { end });
      if (isReadable(stream) && isLastStream) lastStreamCleanup.push(cleanup);
      ret = stream;
    }
  }
  if (ac.signal.aborted || outerSignal?.aborted) process.nextTick(abort);
  return ret;
}

function pipelineDestroyer(stream: Stream, reading: boolean, writing: boolean): { destroy: (err: Error | null | undefined) => void; cleanup: () => void } {
  let finished = false;
  stream.on("close", () => {
    finished = true;
  });
  const cleanup = eos(stream, { readable: reading, writable: writing }, (err?: Error | null) => {
    finished = !err;
  });
  return {
    destroy: (err: Error | null | undefined): void => {
      if (finished) return;
      finished = true;
      destroyer(stream, err || new NodeError("ERR_STREAM_DESTROYED", "Cannot call pipe after a stream was destroyed"));
    },
    cleanup,
  };
}

function pipelinePipe(src: Stream, dst: Stream, finish: (err?: Error | null) => void, finishOnlyHandleError: (err?: Error | null) => void, opts: { end: boolean }): () => void {
  let ended = false;
  dst.on("close", () => {
    // The destination closed before the source completed.
    if (!ended) finishOnlyHandleError(prematureClose());
  });
  // With `end` the listener below ends the destination.
  src.pipe(dst, { end: false });
  if (opts.end) {
    const endFn = (): void => {
      ended = true;
      dst.end!();
    };
    // A source already ended ends the destination now.
    if (isReadableFinished(src)) process.nextTick(endFn);
    else src.once("end", endFn);
  } else {
    finish();
  }
  eos(src, { readable: true, writable: false }, (err?: Error | null) => {
    const rState = src._readableState;
    if (err && (err as NodeError).code === "ERR_STREAM_PREMATURE_CLOSE" && rState?.ended && !rState.errored && !rState.errorEmitted) {
      // A readable that closes before its `end` still emits it, which is
      // what is waited for; piped, the order is not observable.
      src.once("end", () => finish()).once("error", (e: Error) => finish(e));
    } else {
      finish(err);
    }
  });
  return eos(dst, { readable: false, writable: true }, finish);
}

/// `stream/promises`' `pipeline`.
export interface PipelineOptions {
  signal?: AbortSignal | undefined;
  end?: boolean | undefined;
}

type PipelinePromiseArg = Stream | readonly Stream[] | PipelineOptions;

export function pipelinePromise(...args: PipelinePromiseArg[]): Promise<void> {
  return new Promise<void>((resolve, reject) => {
    let signal: AbortSignal | undefined;
    let end: boolean | undefined;
    const streams: PipelineArg[] = [];
    for (let i = 0; i < args.length; i++) {
      const a = args[i]!;
      if (a instanceof Stream) {
        streams.push(a);
      } else if (Array.isArray(a)) {
        streams.push(a as readonly Stream[]);
      } else if (i === args.length - 1) {
        signal = a.signal;
        end = a.end;
      }
    }
    pipelineImpl(pipelineStreams(streams), (err) => {
      if (err) reject(err);
      else resolve();
    }, { signal, end });
  });
}

// --------------------------------------------------------------- duplexify.js

function duplexify(body: any): Duplex {
  if (body instanceof Duplex) return body;
  throw invalidArgType("body", ["Stream", "Iterable", "AsyncIterable", "Function", "{ readable, writable } pair", "Promise"], body);
}

// -------------------------------------------------------------- duplexpair.js

export function duplexPair(options?: DuplexOptions): [Duplex, Duplex] {
  const side0 = new DuplexSide(options);
  const side1 = new DuplexSide(options);
  side0.otherSide = side1;
  side1.otherSide = side0;
  return [side0, side1];
}

class DuplexSide extends Duplex {
  otherSide: DuplexSide | null = null;
  #callback: Callback | null = null;

  constructor(options?: DuplexOptions) {
    super(options);
  }

  override _read(): void {
    const callback = this.#callback;
    if (callback) {
      this.#callback = null;
      callback();
    }
  }

  override _write(chunk: any, _encoding: BufferEncoding, callback: Callback): void {
    if (chunk.length === 0) {
      process.nextTick(callback);
    } else {
      this.otherSide!.push(chunk);
      this.otherSide!.#callback = callback;
    }
  }

  override _final(callback: Callback): void {
    this.otherSide!.on("end", callback);
    this.otherSide!.push(null);
  }

  override _destroy(err: Error | null, callback: Callback): void {
    const other = this.otherSide!;
    if (other !== null && !other.destroyed) {
      other.destroy(err);
    }
    callback(err);
  }
}

// -------------------------------------------------------------- stream.js

export const promises = {
  pipeline: pipelinePromise,
  finished: finishedPromise,
};

export function destroy(stream: Stream, err?: Error | null): void {
  destroyer(stream, err);
}

export function compose(...streams: any[]): Duplex {
  if (streams.length === 0) {
    throw new NodeError("ERR_MISSING_ARGS", "The \"streams\" argument must be specified");
  }
  if (streams.length === 1) {
    return duplexify(streams[0]);
  }
  const head = streams[0] as Stream;
  const tail = streams[streams.length - 1] as Stream;
  for (let i = 0; i < streams.length - 1; i++) {
    (streams[i] as Stream).pipe(streams[i + 1] as Stream);
  }
  const out = new Duplex({
    objectMode: true,
    read(): void {
      if (tail instanceof Readable) tail.resume();
    },
    write(chunk: any, enc: BufferEncoding, cb: Callback): void {
      if (head instanceof Writable || head instanceof Duplex) {
        head.write(chunk, enc, cb);
      } else {
        cb(null);
      }
    },
    final(cb: Callback): void {
      if (head instanceof Writable || head instanceof Duplex) {
        head.end(() => cb(null));
      } else {
        cb(null);
      }
    },
  });
  tail.on("data", (chunk: any) => {
    if (!out.push(chunk) && tail instanceof Readable) tail.pause();
  });
  tail.on("end", () => out.push(null));
  tail.on("error", (err: Error) => out.destroy(err));
  head.on("error", (err: Error) => out.destroy(err));
  return out;
}

export function _isUint8Array(value: unknown): value is Uint8Array {
  return value instanceof Uint8Array;
}

export function _isArrayBufferView(value: unknown): value is ArrayBufferView {
  return ArrayBuffer.isView(value);
}

export function _uint8ArrayToBuffer(chunk: Uint8Array): Buffer {
  return Buffer.from(chunk.buffer as ArrayBuffer, chunk.byteOffset, chunk.byteLength);
}

export default Stream;
