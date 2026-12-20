// `fs.ReadStream` and `fs.WriteStream`, from node's
// `lib/internal/fs/streams.js`: a `Readable` and a `Writable` over a
// descriptor, read and written a chunk at a time through `fs.read` and
// `fs.write` or whatever `options.fs` has instead, on the pool.

import * as binding from "ferrits:internal/fd";
import { Readable, Writable, eos, errorOrDestroy } from "../../stream.ts";
import type { ReadableOptions, WritableOptions, WriteChunk } from "../../stream.ts";
import { NodeError, invalidArgType, outOfRange } from "../errors.ts";

type Callback = (err?: Error | null) => void;
type ErrnoCallback = (err: NodeJS.ErrnoException | null) => void;

/// The operations a stream reads and writes its descriptor through: `fs`'s
/// own by default, a `FileHandle`'s, or a program's `options.fs`.
export interface StreamFs {
  open(path: string, flags: string, mode: number, callback: (err: NodeJS.ErrnoException | null, fd: number) => void): void;
  read(fd: number, buffer: Buffer, offset: number, length: number, position: number | null, callback: (err: NodeJS.ErrnoException | null, bytesRead: number, buffer: Buffer) => void): void;
  write?(fd: number, buffer: Buffer, offset: number, length: number, position: number | null, callback: (err: NodeJS.ErrnoException | null, written: number, buffer: Buffer) => void): void;
  writev?(fd: number, buffers: Buffer[], position: number | null, callback: (err: NodeJS.ErrnoException | null, written: number, buffers: Buffer[]) => void): void;
  close(fd: number, callback: ErrnoCallback): void;
  fsync?(fd: number, callback: ErrnoCallback): void;
}

function errno(err: unknown): NodeJS.ErrnoException {
  return err as NodeJS.ErrnoException;
}

function at(position: number | null): number {
  return position === null ? -1 : position;
}

const fsOps: StreamFs = {
  open(path, flags, mode, callback) {
    binding.open(path, flags, mode).then((fd) => callback(null, fd), (err) => callback(errno(err), -1));
  },
  read(fd, buffer, offset, length, position, callback) {
    binding.read(fd, buffer, offset, length, at(position))
      .then((n) => callback(null, n, buffer), (err) => callback(errno(err), 0, buffer));
  },
  write(fd, buffer, offset, length, position, callback) {
    binding.write(fd, buffer, offset, length, at(position))
      .then((n) => callback(null, n, buffer), (err) => callback(errno(err), 0, buffer));
  },
  writev(fd, buffers, position, callback) {
    binding.writev(fd, buffers, at(position))
      .then((n) => callback(null, n, buffers), (err) => callback(errno(err), 0, buffers));
  },
  close(fd, callback) {
    binding.close(fd).then(() => callback(null), (err) => callback(errno(err)));
  },
  fsync(fd, callback) {
    binding.fsync(fd).then(() => callback(null), (err) => callback(errno(err)));
  },
};

// The operations of a `FileHandle`: its own promise methods, the handle's
// descriptor being the one it closes.
function handleOps(handle: FileHandle): StreamFs {
  return {
    open(_path, _flags, _mode, _callback) {
      throw new NodeError("ERR_METHOD_NOT_IMPLEMENTED", "The open() method is not implemented");
    },
    close(_fd, callback) {
      handle.close().then(() => callback(null), (err) => callback(errno(err)));
    },
    fsync(_fd, callback) {
      handle.sync().then(() => callback(null), (err) => callback(errno(err)));
    },
    read(_fd, buffer, offset, length, position, callback) {
      handle.read(buffer, offset, length, position)
        .then((r) => callback(null, r.bytesRead, r.buffer), (err) => callback(errno(err), 0, buffer));
    },
    write(_fd, buffer, offset, length, position, callback) {
      handle.write(buffer, offset, length, position)
        .then((r) => callback(null, r.bytesWritten, r.buffer), (err) => callback(errno(err), 0, buffer));
    },
    writev(_fd, buffers, position, callback) {
      handle.writev(buffers, position)
        .then((r) => callback(null, r.bytesWritten, r.buffers), (err) => callback(errno(err), 0, buffers));
    },
  };
}

export interface StreamOptions {
  flags?: string | undefined;
  encoding?: BufferEncoding | undefined;
  fd?: number | FileHandle | undefined;
  mode?: number | undefined;
  autoClose?: boolean | undefined;
  emitClose?: boolean | undefined;
  start?: number | undefined;
  signal?: AbortSignal | null | undefined;
  highWaterMark?: number | undefined;
}

export interface ReadStreamOptions extends StreamOptions {
  fs?: StreamFs | null | undefined;
  end?: number | undefined;
}

export interface WriteStreamOptions extends StreamOptions {
  fs?: StreamFs | null | undefined;
  flush?: boolean | undefined;
}

function validateInteger(value: number, name: string): void {
  if (!Number.isInteger(value)) throw outOfRange(name, "an integer", value);
  if (value < 0 || value > Number.MAX_SAFE_INTEGER) throw outOfRange(name, `>= 0 && <= ${Number.MAX_SAFE_INTEGER}`, value);
}

function validatePath(path: string | null | undefined): void {
  if (typeof path !== "string") throw invalidArgType("path", ["string", "Buffer", "URL"], path);
}

function validFd(fd: number): number {
  if (!Number.isInteger(fd) || fd < 0 || fd > 2147483647) throw outOfRange("fd", ">= 0 && <= 2147483647", fd);
  return fd;
}

/// What opening and closing reads off either stream.
interface FileStream {
  fd: number | null;
  readonly path: string | Buffer | null;
  readonly flags: string;
  readonly mode: number;
}

/// What each stream keeps beside the stream: where its descriptor came from
/// and whether a read or a write of it is in flight, which a close waits on.
interface FileState {
  ops: StreamFs;
  handle: FileHandle | null;
  performingIO: boolean;
  ioDone: ((err: Error | null | undefined) => void) | null;
}

function importFd(state: FileState, fd: number | FileHandle, custom: StreamFs | null | undefined): number {
  if (typeof fd === "number") {
    state.ops = custom ?? fsOps;
    return fd;
  }
  if (custom) throw new NodeError("ERR_METHOD_NOT_IMPLEMENTED", "The FileHandle with fs method is not implemented");
  state.handle = fd;
  state.ops = handleOps(fd);
  return fd.fd;
}

function closeStream(stream: FileStream, state: FileState, flush: boolean, err: Error | null | undefined, cb: Callback): void {
  const fd = stream.fd;
  if (fd == null) {
    cb(err);
  } else if (flush && state.ops.fsync) {
    state.ops.fsync(fd, (flushErr) => closeFd(stream, state, fd, err || flushErr, cb));
  } else {
    closeFd(stream, state, fd, err, cb);
  }
}

function closeFd(stream: FileStream, state: FileState, fd: number, err: Error | null | undefined, cb: Callback): void {
  state.ops.close(fd, (er) => cb(er || err));
  stream.fd = null;
}

function construct(stream: FileStream, state: FileState, callback: Callback, opened: (fd: number) => void): void {
  if (typeof stream.fd === "number") {
    callback();
    return;
  }
  state.ops.open(stream.path as string, stream.flags, stream.mode, (er, fd) => {
    if (er) {
      callback(er);
    } else {
      stream.fd = fd;
      callback();
      opened(fd);
    }
  });
}

function destroyFile(stream: FileStream, state: FileState, flush: boolean, err: Error | null, cb: Callback): void {
  // A descriptor is not safe to close while the pool still reads or writes
  // it, so the close waits for the operation in flight to come back.
  if (state.performingIO) {
    state.ioDone = (er) => closeStream(stream, state, flush, err || er, cb);
  } else {
    closeStream(stream, state, flush, err, cb);
  }
}

function ioFinished(state: FileState, err: Error | null | undefined): void {
  const done = state.ioDone;
  state.ioDone = null;
  if (done !== null) done(err);
}

function readOptions(options: BufferEncoding | ReadStreamOptions | undefined): ReadStreamOptions {
  if (options === undefined) return {};
  if (typeof options === "string") return { encoding: options };
  return { ...options };
}

function writeOptions(options: BufferEncoding | WriteStreamOptions | undefined): WriteStreamOptions {
  if (options === undefined) return {};
  if (typeof options === "string") return { encoding: options };
  return { ...options };
}

export class ReadStream<T = Buffer> extends Readable<T> {
  fd: number | null;
  path: string | Buffer | null = null;
  flags: string = "r";
  mode: number = 0o666;
  start: number | undefined;
  end: number;
  pos: number | undefined = undefined;
  bytesRead = 0;
  #file: FileState;

  constructor(path: string | Buffer | null | undefined, options?: BufferEncoding | ReadStreamOptions) {
    const opts = readOptions(options);
    const file: FileState = { ops: fsOps, handle: null, performingIO: false, ioDone: null };
    let fd: number | null = null;
    if (opts.fd != null) fd = validFd(importFd(file, opts.fd, opts.fs));
    else file.ops = opts.fs ?? fsOps;
    super({
      highWaterMark: opts.highWaterMark ?? 64 * 1024,
      encoding: opts.encoding,
      emitClose: opts.emitClose,
      signal: opts.signal ?? undefined,
      autoDestroy: opts.autoClose === undefined ? true : opts.autoClose,
    });
    this.#file = file;
    this.fd = fd;
    if (fd === null) {
      this.path = path ?? null;
      this.flags = opts.flags === undefined ? "r" : opts.flags;
      this.mode = opts.mode === undefined ? 0o666 : opts.mode;
      validatePath(typeof this.path === "string" ? this.path : this.path?.toString());
    }
    this.start = opts.start;
    if (this.start !== undefined) {
      validateInteger(this.start, "start");
      this.pos = this.start;
    }
    if (opts.end === undefined) {
      this.end = Infinity;
    } else {
      this.end = opts.end;
      if (this.end !== Infinity) {
        validateInteger(this.end, "end");
        if (this.start !== undefined && this.start > this.end) {
          throw outOfRange("start", `<= "end" (here: ${this.end})`, this.start);
        }
      }
    }
  }

  get autoClose(): boolean {
    return this._readableState!.autoDestroy;
  }

  set autoClose(value: boolean) {
    this._readableState!.autoDestroy = value;
  }

  get pending(): boolean {
    return this.fd === null;
  }

  override _construct(callback: Callback): void {
    construct(this, this.#file, callback, (fd) => {
      this.emit("open", fd);
      this.emit("ready");
    });
  }

  override _read(size: number): void {
    const n = this.pos !== undefined ? Math.min(this.end - this.pos + 1, size) : Math.min(this.end - this.bytesRead + 1, size);
    if (n <= 0) {
      this.push(null);
      return;
    }
    const buf = Buffer.allocUnsafeSlow(n);
    const file = this.#file;
    file.performingIO = true;
    file.ops.read(this.fd as number, buf, 0, n, this.pos ?? null, (er, bytesRead, filled) => {
      file.performingIO = false;
      if (this.destroyed) {
        ioFinished(file, er);
        return;
      }
      if (er) {
        errorOrDestroy(this, er);
      } else if (bytesRead > 0) {
        const pos = this.pos;
        if (pos !== undefined) this.pos = pos + bytesRead;
        this.bytesRead += bytesRead;
        let chunk = filled;
        if (bytesRead !== chunk.length) {
          // Copied rather than sliced, so a short read does not hold the
          // whole block it was read into.
          const dst = Buffer.allocUnsafeSlow(bytesRead);
          chunk.copy(dst, 0, 0, bytesRead);
          chunk = dst;
        }
        this.push(chunk);
      } else {
        this.push(null);
      }
    });
  }

  override _destroy(err: Error | null, callback: Callback): void {
    destroyFile(this, this.#file, false, err, callback);
  }

  close(callback?: Callback): void {
    if (typeof callback === "function") eos(this, callback);
    this.destroy();
  }
}

export class WriteStream extends Writable {
  fd: number | null;
  path: string | Buffer | null = null;
  flags: string = "w";
  mode: number = 0o666;
  flush: boolean;
  start: number | undefined;
  pos: number | undefined = undefined;
  bytesWritten = 0;
  #file: FileState;

  constructor(path: string | Buffer | null | undefined, options?: BufferEncoding | WriteStreamOptions) {
    const opts = writeOptions(options);
    const file: FileState = { ops: fsOps, handle: null, performingIO: false, ioDone: null };
    let fd: number | null = null;
    if (opts.fd != null) fd = validFd(importFd(file, opts.fd, opts.fs));
    else file.ops = opts.fs ?? fsOps;
    if (!file.ops.write && !file.ops.writev) throw invalidArgType("options.fs.write", "function", file.ops.write);
    super({
      highWaterMark: opts.highWaterMark,
      decodeStrings: true,
      emitClose: opts.emitClose,
      signal: opts.signal ?? undefined,
      autoDestroy: opts.autoClose === undefined ? true : opts.autoClose,
    });
    this.#file = file;
    this.fd = fd;
    if (fd === null) {
      this.path = path ?? null;
      this.flags = opts.flags === undefined ? "w" : opts.flags;
      this.mode = opts.mode === undefined ? 0o666 : opts.mode;
      validatePath(typeof this.path === "string" ? this.path : this.path?.toString());
    }
    this.flush = opts.flush ?? false;
    this.start = opts.start;
    if (this.start !== undefined) {
      validateInteger(this.start, "start");
      this.pos = this.start;
    }
    if (opts.encoding) this.setDefaultEncoding(opts.encoding);
  }

  get autoClose(): boolean {
    return this._writableState!.autoDestroy;
  }

  set autoClose(value: boolean) {
    this._writableState!.autoDestroy = value;
  }

  get pending(): boolean {
    return this.fd === null;
  }

  override _construct(callback: Callback): void {
    construct(this, this.#file, callback, (fd) => {
      this.emit("open", fd);
      this.emit("ready");
    });
  }

  override _write(data: Buffer, _encoding: BufferEncoding, cb: Callback): void {
    const file = this.#file;
    file.performingIO = true;
    this.#writeAll(data, data.length, this.pos ?? null, 0, (er) => {
      file.performingIO = false;
      cb(er);
      if (this.destroyed) ioFinished(file, er);
    });
    const pos = this.pos;
    if (pos !== undefined) this.pos = pos + data.length;
  }

  override _writev(data: WriteChunk[], cb: Callback): void {
    const chunks: Buffer[] = new Array(data.length);
    let size = 0;
    for (let i = 0; i < data.length; i++) {
      const chunk = data[i]!.chunk as Buffer;
      chunks[i] = chunk;
      size += chunk.length;
    }
    const file = this.#file;
    file.performingIO = true;
    this.#writevAll(chunks, size, this.pos ?? null, 0, (er) => {
      file.performingIO = false;
      cb(er);
      if (this.destroyed) ioFinished(file, er);
    });
    const pos = this.pos;
    if (pos !== undefined) this.pos = pos + size;
  }

  #writeAll(data: Buffer, size: number, pos: number | null, retries: number, cb: Callback): void {
    const write = this.#file.ops.write;
    if (!write) {
      this.#writevAll([data], size, pos, retries, cb);
      return;
    }
    write(this.fd as number, data, 0, size, pos, (failed, bytesWritten, buffer) => {
      let er: NodeJS.ErrnoException | null = failed;
      let written = bytesWritten;
      // Nothing could be written now, and the write is tried again.
      if (er?.code === "EAGAIN") {
        er = null;
        written = 0;
      }
      if (this.destroyed || er) {
        cb(er || new NodeError("ERR_STREAM_DESTROYED", "Cannot call write after a stream was destroyed"));
        return;
      }
      this.bytesWritten += written;
      const tries = written ? 0 : retries + 1;
      const left = size - written;
      const next = pos === null ? null : pos + written;
      if (tries > 5) cb(new NodeError("ERR_SYSTEM_ERROR", "A system error occurred: write failed"));
      else if (left) this.#writeAll(buffer.subarray(written), left, next, tries, cb);
      else cb();
    });
  }

  #writevAll(chunks: Buffer[], size: number, pos: number | null, retries: number, cb: Callback): void {
    const writev = this.#file.ops.writev;
    if (!writev) {
      this.#writeAll(Buffer.concat(chunks), size, pos, retries, cb);
      return;
    }
    writev(this.fd as number, chunks, pos, (failed, bytesWritten, buffers) => {
      let er: NodeJS.ErrnoException | null = failed;
      let written = bytesWritten;
      if (er?.code === "EAGAIN") {
        er = null;
        written = 0;
      }
      if (this.destroyed || er) {
        cb(er || new NodeError("ERR_STREAM_DESTROYED", "Cannot call writev after a stream was destroyed"));
        return;
      }
      this.bytesWritten += written;
      const tries = written ? 0 : retries + 1;
      const left = size - written;
      const next = pos === null ? null : pos + written;
      if (tries > 5) cb(new NodeError("ERR_SYSTEM_ERROR", "A system error occurred: writev failed"));
      else if (left) this.#writevAll([Buffer.concat(buffers).subarray(written)], left, next, tries, cb);
      else cb();
    });
  }

  override _destroy(err: Error | null, callback: Callback): void {
    destroyFile(this, this.#file, this.flush, err, callback);
  }

  close(callback?: Callback): void {
    if (callback) {
      if (this.closed) {
        process.nextTick(callback);
        return;
      }
      this.on("close", callback);
    }
    // A stream that does not close itself is destroyed once it finishes.
    if (!this.autoClose) this.on("finish", () => this.destroy());
    this.end();
  }

  destroySoon(): this {
    return this.end();
  }
}

type ReadStreamChunk<O> = O extends BufferEncoding
  ? string
  : O extends { encoding: BufferEncoding }
    ? string
    : "encoding" extends keyof O
      ? string | Buffer
      : Buffer;

export function createReadStream<O extends BufferEncoding | ReadStreamOptions | undefined = undefined>(
  path: string | Buffer,
  options?: O,
): ReadStream<ReadStreamChunk<O>> {
  return new ReadStream<ReadStreamChunk<O>>(path, options);
}

export function createWriteStream(path: string | Buffer, options?: BufferEncoding | WriteStreamOptions): WriteStream {
  return new WriteStream(path, options);
}

declare global {
  interface FileHandle {
    createReadStream(options?: ReadStreamOptions): ReadStream;
    createWriteStream(options?: WriteStreamOptions): WriteStream;
    readLines(options?: ReadStreamOptions): AsyncGenerator<string>;
    readableWebStream(options?: { autoClose?: boolean }): ReadableStream<Uint8Array>;
  }
}

// A `FileHandle`'s streams read and write through the handle, which node's
// `FileHandle.createReadStream` hands the stream as its `fd`.
FileHandle.prototype.createReadStream = function (options?: ReadStreamOptions): ReadStream {
  return new ReadStream(undefined, { ...options, fd: this });
};

FileHandle.prototype.createWriteStream = function (options?: WriteStreamOptions): WriteStream {
  return new WriteStream(undefined, { ...options, fd: this });
};

FileHandle.prototype.readLines = function (options?: ReadStreamOptions): AsyncGenerator<string> {
  const fh = this;
  const start = options?.start ?? 0;
  const end = options?.end;
  async function* iterate(): AsyncGenerator<string> {
    const buf = Buffer.allocUnsafe(16384);
    const decoder = new TextDecoder("utf-8");
    let leftover = "";
    let pos = start;
    while (true) {
      let toRead = buf.byteLength;
      if (end !== undefined) {
        const rem = end - pos + 1;
        if (rem <= 0) break;
        if (rem < toRead) toRead = rem;
      }
      const res = await fh.read(buf, 0, toRead, pos);
      if (res.bytesRead === 0) break;
      pos += res.bytesRead;
      leftover += decoder.decode(buf.subarray(0, res.bytesRead), { stream: true });
      let idx = leftover.indexOf("\n");
      while (idx !== -1) {
        let line = leftover.slice(0, idx);
        if (line.length > 0 && line.charCodeAt(line.length - 1) === 13) {
          line = line.slice(0, line.length - 1);
        }
        yield line;
        leftover = leftover.slice(idx + 1);
        idx = leftover.indexOf("\n");
      }
    }
    leftover += decoder.decode();
    if (leftover.length > 0) {
      if (leftover.charCodeAt(leftover.length - 1) === 13) {
        leftover = leftover.slice(0, leftover.length - 1);
      }
      yield leftover;
    }
  }
  return iterate();
};

FileHandle.prototype.readableWebStream = function (
  options?: { autoClose?: boolean },
): ReadableStream<Uint8Array> {
  const fh = this;
  const autoClose = options?.autoClose ?? false;
  return new ReadableStream<Uint8Array>({
    async pull(controller) {
      const buf = Buffer.allocUnsafe(16384);
      const res = await fh.read(buf, 0, buf.byteLength, null);
      if (res.bytesRead === 0) {
        controller.close();
        if (autoClose) await fh.close();
      } else {
        const chunk = res.bytesRead === buf.byteLength ? buf : buf.subarray(0, res.bytesRead);
        controller.enqueue(chunk);
      }
    },
    cancel() {
      if (autoClose) {
        void fh.close();
      }
    },
  });
};
