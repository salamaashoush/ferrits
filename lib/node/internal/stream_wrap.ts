// The `Socket` over a `stream_wrap` handle, from node's `net.Socket` and
// `internal/stream_base_commons.js`, cut to what a pipe is: no connecting, no
// address and no timeout, only a descriptor read as the poller says it can be
// and written as the kernel takes it.
//
// The handle calls back into two functions registered once. A read pushes
// what arrived and stops the handle where the push says the buffer is full; a
// write is tried on the spot and finishes there where the kernel takes all of
// it, so a write to a child that keeps up costs no turn of the loop.

import * as uv from "tsllvm:internal/uv";
import * as pipe from "tsllvm:internal/pipe_wrap";
import { Duplex } from "../stream.ts";
import type { WriteChunk } from "../stream.ts";
import { NodeError } from "./errors.ts";

export type StreamHandle = ReturnType<typeof pipe.open>;

type Callback = (err?: Error | null) => void;

// libuv's end of file, which the handle hands `onRead` where node's does.
const UV_EOF = -4095;

export class Socket extends Duplex<string | Buffer, Buffer> {
  // node's is `kHandle` behind a `_handle` accessor, so it is neither printed
  // nor written as JSON with the socket.
  #handle: StreamHandle | null;
  #reading = false;
  // The write the handle is finishing, which is one at a time: `Writable`
  // holds the rest until this one's callback runs.
  #writing: Callback | null = null;
  #peerEnded = false;
  #bytesRead = 0;
  #bytesWritten = 0;

  constructor(handle: StreamHandle | null, readable: boolean) {
    super({ allowHalfOpen: false, emitClose: false, autoDestroy: true, decodeStrings: false, readable });
    this.#handle = handle;
    this.on("end", () => {
      if (!this.allowHalfOpen) this.#peerEnded = true;
    });
    if (handle) {
      handle.onRead((nread, buffer) => this.#onRead(nread, buffer));
      handle.onWrite((status) => this.#onWrite(status));
      if (readable) this.read(0);
    }
  }

  get _handle(): StreamHandle | null {
    return this.#handle;
  }

  get bytesRead(): number {
    return this.#handle ? this.#handle.bytesRead : this.#bytesRead;
  }

  get bytesWritten(): number {
    return this.#handle ? this.#handle.bytesWritten : this.#bytesWritten;
  }

  #onRead(nread: number, buffer: Buffer): void {
    if (nread > 0 && !this.destroyed) {
      if (!this.push(buffer)) {
        this.#reading = false;
        const handle = this.#handle;
        if (handle) {
          const err = handle.readStop();
          if (err) this.destroy(uv.errnoException(err, "read"));
        }
      }
      return;
    }
    if (nread === 0) return;
    if (nread !== UV_EOF) {
      this.destroy(uv.errnoException(nread, "read"));
      return;
    }
    if (!this._readableState.endEmitted) {
      this.push(null);
      this.read(0);
    }
  }

  #onWrite(status: number): void {
    const cb = this.#writing;
    this.#writing = null;
    if (!cb) return;
    if (status < 0) cb(uv.errnoException(status, "write"));
    else cb(null);
  }

  #tryReadStart(handle: StreamHandle): void {
    this.#reading = true;
    const err = handle.readStart();
    if (err) this.destroy(uv.errnoException(err, "read"));
  }

  override _read(_n: number): void {
    const handle = this.#handle;
    if (handle && !this.#reading) this.#tryReadStart(handle);
  }

  // `afterWriteDispatched`: a write the kernel took whole finishes here, one
  // that failed is its error here, and one that waits finishes in `onWrite`.
  #dispatched(ret: number, cb: Callback): void {
    if (ret < 0) cb(uv.errnoException(ret, "write"));
    else if (ret === 0) cb(null);
    else this.#writing = cb;
  }

  override _write(chunk: string | Buffer, encoding: BufferEncoding, cb: Callback): void {
    const handle = this.#handle;
    if (!handle) {
      cb(new NodeError("ERR_SOCKET_CLOSED", "Socket is closed"));
      return;
    }
    if (typeof chunk !== "string") this.#dispatched(handle.writeBuffer(chunk), cb);
    else if (encoding === "utf8" || encoding === "utf-8") this.#dispatched(handle.writeUtf8String(chunk), cb);
    else this.#dispatched(handle.writeBuffer(Buffer.from(chunk, encoding)), cb);
  }

  override _writev(chunks: WriteChunk<Buffer>[], cb: Callback): void {
    const handle = this.#handle;
    if (!handle) {
      cb(new NodeError("ERR_SOCKET_CLOSED", "Socket is closed"));
      return;
    }
    const buffers: Buffer[] = [];
    for (const { chunk, encoding } of chunks) {
      buffers.push(typeof chunk === "string" ? Buffer.from(chunk, encoding) : chunk);
    }
    this.#dispatched(handle.writev(buffers), cb);
  }

  // `writeAfterFIN`: once the other side has ended a socket that is not half
  // open, a write is node's `EPIPE` rather than a write.
  override write(chunk: Buffer | string | Uint8Array, encoding?: BufferEncoding | Callback | null, cb?: Callback): boolean {
    if (!this.#peerEnded || !this.writableEnded) return super.write(chunk, encoding, cb);
    const callback = typeof encoding === "function" ? encoding : cb;
    const er = new NodeError("EPIPE", "This socket has been ended by the other party");
    if (callback) process.nextTick(() => callback(er));
    this.destroy(er);
    return false;
  }

  override _final(cb: Callback): void {
    const handle = this.#handle;
    if (!handle) {
      cb(null);
      return;
    }
    const err = handle.shutdown(() => cb(null));
    if (err !== 0) cb(uv.errnoException(err, "shutdown"));
  }

  destroySoon(): void {
    if (this.writable) this.end();
    if (this.writableFinished) this.destroy();
    else this.once("finish", () => this.destroy());
  }

  // The handle goes now and `close` follows once it has, a turn later, which
  // is where libuv's close callback runs node's.
  override _destroy(exception: Error | null, cb: Callback): void {
    const handle = this.#handle;
    const hadError = exception ? true : false;
    if (handle) {
      this.#bytesRead = handle.bytesRead;
      this.#bytesWritten = handle.bytesWritten;
      this.#reading = false;
      handle.close();
      this.#handle = null;
      cb(exception);
      setImmediate(() => this.emit("close", hadError));
    } else {
      cb(exception);
      process.nextTick(() => this.emit("close", hadError));
    }
  }
}
