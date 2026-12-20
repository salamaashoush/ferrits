// Chrome's `DecoderTemplate`, which `AudioDecoder` and `VideoDecoder` both
// are: a method validates and throws where the program called it, and what
// it asks for is a request worked through in a task of its own, so an output,
// an error and a settled flush reach the program after the call that caused
// them returns. A flush sends the end of the stream and then opens the codec
// afresh with the configuration it had.

import { domException } from "./buffers.ts";
import {
  type CodecState,
  type WebCodecsErrorCallback,
  abortError,
  closedError,
  prefix,
  report,
  unconfiguredError,
} from "./codec.ts";

const CONFIGURE = 0;
const DECODE = 1;
const FLUSH = 2;
const RESET = 3;

export interface DecodeRequest<C, K> {
  type: number;
  generation: number;
  config: C | null;
  // Why `configure` will fail once it is worked, which Chrome decides at the
  // call and reports from the queue.
  refusal: string | null;
  chunk: K | null;
  // What `MakeInput` made of the chunk for the codec, where that is not the
  // chunk's own bytes, and why it made nothing, which the request fails with
  // once it is worked.
  input: Uint8Array | null;
  status: string | null;
  resolve: (() => void) | null;
  reject: ((error: DOMException) => void) | null;
}

function request<C, K>(type: number, generation: number): DecodeRequest<C, K> {
  return {
    type, generation, config: null, refusal: null, chunk: null, input: null, status: null, resolve: null, reject: null,
  };
}

export abstract class DecoderTemplate<C, K, O> extends EventTarget {
  _state: CodecState = "unconfigured";
  _output: ((output: O) => void) | null;
  _error: WebCodecsErrorCallback | null;
  _requests: DecodeRequest<C, K>[] = [];
  _pending = 0;
  _generation = 0;
  _requireKey = true;
  _active: C | null = null;
  _working = false;
  _dequeueOwed = false;
  _closing = false;
  _failure: DOMException | null = null;
  _ondequeue: ((event: Event) => void) | null = null;
  _ondequeueListening = false;

  constructor(output: (output: O) => void, error: WebCodecsErrorCallback) {
    super();
    this._output = output;
    this._error = error;
  }

  // The interface's name, which every message Chrome words carries.
  abstract _name(): string;
  // `IsValidConfig`: what `configure` throws a `TypeError` for, or null.
  abstract _invalid(config: C): string | null;
  // The configuration as the request keeps it, and why it will be refused.
  abstract _copy(config: C): C;
  abstract _refusal(config: C): string | null;
  // `MakeInput`'s key frame check: the message a `DataError` carries, or null.
  abstract _keyError(chunk: K, verify: boolean, input: Uint8Array | null): string | null;
  // The bytes the codec is handed for a chunk, where they are not the
  // chunk's own, or why there are none.
  _makeInput(_chunk: K, _verify: boolean): [Uint8Array | null, string | null] {
    return [null, null];
  }
  // The codec for a configuration, false where there is none, and what the
  // program is told then.
  abstract _open(config: C): boolean;
  abstract _openError(): DOMException;
  abstract _decodeChunk(chunk: K, input: Uint8Array | null): boolean;
  // The end of the stream sent and the codec opened afresh.
  abstract _drain(config: C): boolean;
  abstract _resetCodec(): void;
  abstract _closeCodec(): void;

  get state(): CodecState { return this._state; }
  get decodeQueueSize(): number { return this._pending; }

  get ondequeue(): ((event: Event) => void) | null { return this._ondequeue; }
  set ondequeue(handler: ((event: Event) => void) | null) {
    this._ondequeue = handler;
    if (handler !== null && !this._ondequeueListening) {
      this._ondequeueListening = true;
      this.addEventListener("dequeue", (event: Event) => {
        const current = this._ondequeue;
        if (current !== null) current(event);
      });
    }
  }

  configure(config: C): void {
    const owner = this._name();
    if (this._state === "closed") throw closedError("configure", "decode", owner);
    const why = this._invalid(config);
    if (why !== null) throw new TypeError(prefix("configure", owner) + why);
    const r = request<C, K>(CONFIGURE, this._generation);
    r.config = this._copy(config);
    r.refusal = this._refusal(config);
    this._state = "configured";
    this._requireKey = true;
    this._push(r);
  }

  decode(chunk: K): void {
    const owner = this._name();
    if (this._state === "closed") throw closedError("decode", "decode", owner);
    if (this._state === "unconfigured") throw unconfiguredError("decode", owner);
    const [input, status] = this._makeInput(chunk, this._requireKey);
    if (status === null) {
      const key = this._keyError(chunk, this._requireKey, input);
      if (key !== null) throw domException("DataError", key);
      this._requireKey = false;
    }
    const r = request<C, K>(DECODE, this._generation);
    r.chunk = chunk;
    r.input = input;
    r.status = status;
    this._pending++;
    this._push(r);
  }

  flush(): Promise<void> {
    const owner = this._name();
    if (this._state === "closed") return Promise.reject(closedError("flush", "flush", owner));
    if (this._state === "unconfigured") return Promise.reject(unconfiguredError("flush", owner));
    this._requireKey = true;
    const r = request<C, K>(FLUSH, this._generation);
    const done = new Promise<void>((resolve, reject) => {
      r.resolve = resolve;
      r.reject = reject;
    });
    this._push(r);
    return done;
  }

  reset(): void {
    if (this._state === "closed") throw closedError("reset", "reset", this._name());
    this._resetAlgorithm();
  }

  close(): void {
    if (this._state === "closed") throw closedError("close", "close", this._name());
    this._shutdown(null);
  }

  _push(r: DecodeRequest<C, K>): void {
    this._requests.push(r);
    if (!this._working) {
      this._working = true;
      setImmediate(() => this._work());
    }
  }

  // Every request a task has, in order. One whose generation a reset or a
  // close has passed is dropped, and a flush among them is told why.
  _work(): void {
    this._working = false;
    while (this._requests.length > 0 && this._state !== "closed") {
      const r = this._requests.shift()!;
      if (r.generation !== this._generation) {
        if (r.reject !== null) r.reject(this._failure ?? abortError(this._closing));
        continue;
      }
      if (r.type === CONFIGURE) {
        if (!this._configure(r)) return;
      } else if (r.type === DECODE) {
        this._pending--;
        this._scheduleDequeue();
        if (r.status !== null) {
          this._shutdown(domException("EncodingError", "Decoder error."));
          return;
        }
        if (!this._decodeChunk(r.chunk!, r.input)) return;
      } else if (r.type === FLUSH) {
        const active = this._active;
        if (active !== null && !this._drain(active)) {
          this._shutdown(domException("EncodingError", "Error during flush."));
          return;
        }
        if (r.resolve !== null) r.resolve();
      } else if (r.type === RESET) {
        this._resetCodec();
      }
    }
  }

  _configure(r: DecodeRequest<C, K>): boolean {
    if (r.refusal !== null) {
      this._shutdown(domException("NotSupportedError", r.refusal));
      return false;
    }
    const config = r.config!;
    this._closeCodec();
    if (!this._open(config)) {
      this._shutdown(this._openError());
      return false;
    }
    this._active = config;
    return true;
  }

  // An output, unless a reset or a close since the decode that made it has
  // taken it away.
  _emit(output: O, generation: number): void {
    if (generation !== this._generation || this._state !== "configured") return;
    const callback = this._output;
    if (callback === null) return;
    try {
      callback(output);
    } catch (e) {
      report(e);
    }
  }

  _scheduleDequeue(): void {
    if (this._dequeueOwed) return;
    this._dequeueOwed = true;
    setImmediate(() => {
      this._dequeueOwed = false;
      this.dispatchEvent(new Event("dequeue"));
    });
  }

  _resetAlgorithm(): void {
    if (this._state === "unconfigured") return;
    this._state = "unconfigured";
    this._generation++;
    this._pending = 0;
    this._scheduleDequeue();
    const passed = this._requests;
    this._requests = [];
    for (const r of passed) if (r.reject !== null) r.reject(this._failure ?? abortError(this._closing));
    this._push(request<C, K>(RESET, this._generation));
  }

  // Chrome's `Shutdown`: what is waiting is rejected with the error, or as
  // aborted by a close, the codec goes, and the error callback is told last.
  _shutdown(error: DOMException | null): void {
    if (this._state === "closed") return;
    this._closing = true;
    this._failure = error;
    this._resetAlgorithm();
    this._requests = [];
    this._state = "closed";
    const callback = this._error;
    this._output = null;
    this._error = null;
    this._closeCodec();
    this._active = null;
    this._pending = 0;
    this._scheduleDequeue();
    if (error !== null && callback !== null) {
      try {
        callback(error);
      } catch (e) {
        report(e);
      }
    }
  }
}
