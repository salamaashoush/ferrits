// `node:fs`: the table under `ferrits:internal/fs` is the binding, as
// `internalBinding("fs")` is under node's `lib/fs.js`, and what node writes
// in JavaScript over it is here. Every name this file does not declare is the
// table's.

import * as fd from "ferrits:internal/fd";
import * as fsBinding from "ferrits:internal/fs";
import type { Dirent, Stats } from "ferrits:internal/fs";
import * as fspBinding from "ferrits:internal/fs/promises";
import { invalidArgType } from "./internal/errors.ts";

export * from "ferrits:internal/fs";
export {
  ReadStream,
  WriteStream,
  ReadStream as FileReadStream,
  WriteStream as FileWriteStream,
  createReadStream,
  createWriteStream,
} from "./internal/fs/streams.ts";

type NoParamCallback = (err: NodeJS.ErrnoException | null) => void;
type CountCallback<B> = (err: NodeJS.ErrnoException | null, count: number, buffer: B) => void;

function fail(err: unknown): NodeJS.ErrnoException {
  return err as NodeJS.ErrnoException;
}

function fileMode(mode: number | string | undefined | null, fallback: number): number {
  if (mode == null) return fallback;
  if (typeof mode === "number") return mode;
  return parseInt(mode, 8);
}

function position(at: number | bigint | null | undefined): number {
  if (at == null) return -1;
  return typeof at === "bigint" ? Number(at) : at;
}

export function open(path: string, callback: (err: NodeJS.ErrnoException | null, fd: number) => void): void;
export function open(path: string, flags: string | undefined, callback: (err: NodeJS.ErrnoException | null, fd: number) => void): void;
export function open(path: string, flags: string | undefined, mode: number | string | undefined | null, callback: (err: NodeJS.ErrnoException | null, fd: number) => void): void;
export function open(
  path: string,
  flags?: string | ((err: NodeJS.ErrnoException | null, fd: number) => void),
  mode?: number | string | null | ((err: NodeJS.ErrnoException | null, fd: number) => void),
  callback?: (err: NodeJS.ErrnoException | null, fd: number) => void,
): void {
  let cb = callback;
  let flag: string = "r";
  let perm = 0o666;
  if (typeof flags === "function") {
    cb = flags;
  } else {
    if (flags !== undefined) flag = flags;
    if (typeof mode === "function") cb = mode;
    else perm = fileMode(mode, 0o666);
  }
  const done = cb;
  if (typeof done !== "function") throw invalidArgType("cb", "function", done);
  fd.open(path, flag, perm).then((n) => done(null, n), (err) => done(fail(err), 0));
}

export function read<B extends Uint8Array>(
  fd: number,
  buffer: B,
  offset: number,
  length: number,
  position: number | bigint | null,
  callback: CountCallback<B>,
): void;
export function read<B extends Uint8Array>(
  fd: number,
  buffer: B,
  options: { offset?: number; length?: number; position?: number | bigint | null },
  callback: CountCallback<B>,
): void;
export function read(fd: number, callback: CountCallback<Buffer>): void;
export function read<B extends Uint8Array>(
  descriptor: number,
  buffer: B | CountCallback<Buffer>,
  offsetOrOptions?: number | { offset?: number; length?: number; position?: number | bigint | null } | CountCallback<B>,
  length?: number | CountCallback<B>,
  at?: number | bigint | null,
  callback?: CountCallback<B>,
): void {
  if (typeof buffer === "function") {
    const done = buffer;
    const fresh = Buffer.alloc(16384);
    fd.read(descriptor, fresh, 0, fresh.byteLength, -1)
      .then((n) => done(null, n, fresh), (err) => done(fail(err), 0, fresh));
    return;
  }
  let offset = 0;
  let want = buffer.byteLength;
  let from = -1;
  let cb: CountCallback<B> | undefined = callback;
  if (typeof offsetOrOptions === "object" && offsetOrOptions !== null) {
    offset = offsetOrOptions.offset ?? 0;
    want = offsetOrOptions.length ?? buffer.byteLength - offset;
    from = position(offsetOrOptions.position);
    if (typeof length === "function") cb = length;
  } else if (typeof offsetOrOptions === "function") {
    cb = offsetOrOptions;
  } else {
    offset = offsetOrOptions ?? 0;
    want = typeof length === "number" ? length : buffer.byteLength - offset;
    from = position(at);
  }
  const done = cb;
  if (typeof done !== "function") throw invalidArgType("cb", "function", done);
  if ((want | 0) === 0) {
    process.nextTick(() => done(null, 0, buffer));
    return;
  }
  fd.read(descriptor, buffer, offset, want | 0, from).then((n) => done(null, n, buffer), (err) => done(fail(err), 0, buffer));
}

export function write<B extends Uint8Array>(
  fd: number,
  buffer: B,
  offset: number | null | undefined,
  length: number | null | undefined,
  position: number | bigint | null | undefined,
  callback: CountCallback<B>,
): void;
export function write<B extends Uint8Array>(
  fd: number,
  buffer: B,
  offset: number | null | undefined,
  length: number | null | undefined,
  callback: CountCallback<B>,
): void;
export function write<B extends Uint8Array>(
  fd: number,
  buffer: B,
  offset: number | null | undefined,
  callback: CountCallback<B>,
): void;
export function write<B extends Uint8Array>(fd: number, buffer: B, callback: CountCallback<B>): void;
export function write<B extends Uint8Array>(
  descriptor: number,
  buffer: B,
  offset?: number | null | CountCallback<B>,
  length?: number | null | CountCallback<B>,
  at?: number | bigint | null | CountCallback<B>,
  callback?: CountCallback<B>,
): void {
  let cb = callback;
  if (typeof at === "function") cb = at;
  else if (typeof length === "function") cb = length;
  else if (typeof offset === "function") cb = offset;
  const done = cb;
  if (typeof done !== "function") throw invalidArgType("cb", "function", done);
  const from = typeof offset === "number" ? offset : 0;
  const want = typeof length === "number" ? length : buffer.byteLength - from;
  const to = typeof at === "number" || typeof at === "bigint" ? position(at) : -1;
  fd.write(descriptor, buffer, from, want, to).then((n) => done(null, n, buffer), (err) => done(fail(err), 0, buffer));
}

export function writev<B extends Uint8Array>(
  fd: number,
  buffers: readonly B[],
  callback: (err: NodeJS.ErrnoException | null, bytesWritten: number, buffers: B[]) => void,
): void;
export function writev<B extends Uint8Array>(
  fd: number,
  buffers: readonly B[],
  position: number | null,
  callback: (err: NodeJS.ErrnoException | null, bytesWritten: number, buffers: B[]) => void,
): void;
export function writev<B extends Uint8Array>(
  descriptor: number,
  buffers: readonly B[],
  at: number | null | ((err: NodeJS.ErrnoException | null, bytesWritten: number, buffers: B[]) => void),
  callback?: (err: NodeJS.ErrnoException | null, bytesWritten: number, buffers: B[]) => void,
): void {
  const done = typeof at === "function" ? at : callback;
  if (typeof done !== "function") throw invalidArgType("cb", "function", done);
  const to = typeof at === "number" ? at : -1;
  const held = buffers as B[];
  fd.writev(descriptor, held, to).then((n) => done(null, n, held), (err) => done(fail(err), 0, held));
}

function defaultCloseCallback(err: NodeJS.ErrnoException | null): void {
  if (err !== null) throw err;
}

export function close(descriptor: number, callback: NoParamCallback = defaultCloseCallback): void {
  fd.close(descriptor).then(() => callback(null), (err) => callback(fail(err)));
}

export function fsync(descriptor: number, callback: NoParamCallback): void {
  fd.fsync(descriptor).then(() => callback(null), (err) => callback(fail(err)));
}

export function fdatasync(descriptor: number, callback: NoParamCallback): void {
  fd.fdatasync(descriptor).then(() => callback(null), (err) => callback(fail(err)));
}

export interface OpenAsBlobOptions {
  type?: string;
}

export async function openAsBlob(path: string, options?: OpenAsBlobOptions): Promise<Blob> {
  const bytes = await fspBinding.readFile(path);
  return options?.type !== undefined ? new Blob([bytes], { type: options.type }) : new Blob([bytes]);
}

export function openAsBlobSync(path: string, options?: OpenAsBlobOptions): Blob {
  const bytes = fsBinding.readFileSync(path);
  return options?.type !== undefined ? new Blob([bytes], { type: options.type }) : new Blob([bytes]);
}

export function exists(path: string, callback: (exists: boolean) => void): void {
  const ok = fsBinding.existsSync(path);
  queueMicrotask(() => callback(ok));
}

export function fstat(
  descriptor: number,
  callback: (err: NodeJS.ErrnoException | null, stats: Stats) => void,
): void {
  try {
    const st = fsBinding.fstatSync(descriptor);
    queueMicrotask(() => callback(null, st));
  } catch (err) {
    queueMicrotask(() => callback(fail(err), undefined as unknown as Stats));
  }
}

export function ftruncate(
  descriptor: number,
  lenOrCb: number | NoParamCallback,
  callback?: NoParamCallback,
): void {
  const len = typeof lenOrCb === "number" ? lenOrCb : 0;
  const done = typeof lenOrCb === "function" ? lenOrCb : callback;
  if (typeof done !== "function") throw invalidArgType("cb", "function", done);
  try {
    fsBinding.ftruncateSync(descriptor, len);
    queueMicrotask(() => done(null));
  } catch (err) {
    queueMicrotask(() => done(fail(err)));
  }
}

export function fchmod(descriptor: number, mode: number | string, callback: NoParamCallback): void {
  try {
    fsBinding.fchmodSync(descriptor, fileMode(mode, 0o666));
    queueMicrotask(() => callback(null));
  } catch (err) {
    queueMicrotask(() => callback(fail(err)));
  }
}

export function fchown(descriptor: number, uid: number, gid: number, callback: NoParamCallback): void {
  try {
    fsBinding.fchownSync(descriptor, uid, gid);
    queueMicrotask(() => callback(null));
  } catch (err) {
    queueMicrotask(() => callback(fail(err)));
  }
}

export function futimes(
  descriptor: number,
  atime: number | Date,
  mtime: number | Date,
  callback: NoParamCallback,
): void {
  try {
    const a = atime instanceof Date ? atime.getTime() / 1000 : atime;
    const m = mtime instanceof Date ? mtime.getTime() / 1000 : mtime;
    fsBinding.futimesSync(descriptor, a, m);
    queueMicrotask(() => callback(null));
  } catch (err) {
    queueMicrotask(() => callback(fail(err)));
  }
}

export function lchmodSync(path: string, mode: number | string): void {
  fsBinding.chmodSync(path, fileMode(mode, 0o666));
}

export function lchmod(path: string, mode: number | string, callback: NoParamCallback): void {
  try {
    lchmodSync(path, mode);
    queueMicrotask(() => callback(null));
  } catch (err) {
    queueMicrotask(() => callback(fail(err)));
  }
}

export function mkdtempDisposableSync(prefix: string): { path: string; remove(): void; [Symbol.dispose](): void } {
  const dir = fsBinding.mkdtempSync(prefix);
  let removed = false;
  const remove = (): void => {
    if (removed) return;
    removed = true;
    fsBinding.rmSync(dir, { recursive: true, force: true });
  };
  return {
    path: dir,
    remove,
    [Symbol.dispose](): void {
      remove();
    },
  };
}

const MKSTEMP_CHARS = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";

function mkstempSuffix(): string {
  let out = "";
  for (let i = 0; i < 6; i++) {
    out += MKSTEMP_CHARS[Math.floor(Math.random() * 62)]!;
  }
  return out;
}

export interface MkstempOptions {
  encoding?: BufferEncoding | "buffer" | null;
}

export interface MkstempResult<P extends string | Buffer = string> {
  path: P;
  fd: number;
}

export function mkstempSync(prefix: string, options: "buffer" | { encoding: "buffer" }): MkstempResult<Buffer>;
export function mkstempSync(prefix: string, options?: BufferEncoding | MkstempOptions | null): MkstempResult<string>;
export function mkstempSync(
  prefix: string,
  options?: BufferEncoding | "buffer" | MkstempOptions | null,
): MkstempResult<string | Buffer> {
  if (typeof prefix !== "string") throw invalidArgType("prefix", "string", prefix);
  const enc = typeof options === "string" ? options : options?.encoding ?? "utf8";
  for (let attempt = 0; attempt < 128; attempt++) {
    const candidate = `${prefix}${mkstempSuffix()}`;
    try {
      const descriptor = fsBinding.openSync(candidate, "wx+", 0o600);
      return {
        path: enc === "buffer" ? Buffer.from(candidate) : candidate,
        fd: descriptor,
      };
    } catch (err) {
      const e = err as { code?: string };
      if (e && e.code === "EEXIST") continue;
      throw err;
    }
  }
  const e = new Error(`EEXIST: file already exists, mkstemp '${prefix}XXXXXX'`) as NodeJS.ErrnoException;
  e.code = "EEXIST";
  throw e;
}

export function mkstemp(
  prefix: string,
  callback: (err: NodeJS.ErrnoException | null, result: MkstempResult<string>) => void,
): void;
export function mkstemp(
  prefix: string,
  options: "buffer" | { encoding: "buffer" },
  callback: (err: NodeJS.ErrnoException | null, result: MkstempResult<Buffer>) => void,
): void;
export function mkstemp(
  prefix: string,
  options: BufferEncoding | MkstempOptions | null | undefined,
  callback: (err: NodeJS.ErrnoException | null, result: MkstempResult<string>) => void,
): void;
export function mkstemp(
  prefix: string,
  optionsOrCb:
    | BufferEncoding
    | "buffer"
    | MkstempOptions
    | null
    | undefined
    | ((err: NodeJS.ErrnoException | null, result: MkstempResult<any>) => void),
  callback?: (err: NodeJS.ErrnoException | null, result: MkstempResult<any>) => void,
): void {
  if (typeof prefix !== "string") throw invalidArgType("prefix", "string", prefix);
  let enc: string = "utf8";
  let done = callback;
  if (typeof optionsOrCb === "function") {
    done = optionsOrCb;
  } else if (typeof optionsOrCb === "string") {
    enc = optionsOrCb;
  } else if (optionsOrCb && optionsOrCb.encoding) {
    enc = optionsOrCb.encoding;
  }
  if (typeof done !== "function") throw invalidArgType("cb", "function", done);
  const cb = done;
  let attempts = 0;
  const tryOpen = (): void => {
    const candidate = `${prefix}${mkstempSuffix()}`;
    fd.open(candidate, "wx+", 0o600).then(
      (descriptor) => {
        cb(null, {
          path: enc === "buffer" ? Buffer.from(candidate) : candidate,
          fd: descriptor,
        });
      },
      (err) => {
        const e = err as { code?: string };
        if (e && e.code === "EEXIST" && ++attempts < 128) {
          tryOpen();
          return;
        }
        cb(fail(err), undefined as unknown as MkstempResult<any>);
      },
    );
  };
  tryOpen();
}

declare global {
  interface Dir {
    entries(): AsyncGenerator<Dirent>;
  }
}

Dir.prototype.entries = async function* (): AsyncGenerator<Dirent> {
  try {
    while (true) {
      const entry = await this.read();
      if (entry === null) break;
      yield entry;
    }
  } finally {
    await this.close();
  }
};

export function opendir(
  path: string,
  callback: (err: NodeJS.ErrnoException | null, dir: ReturnType<typeof fsBinding.opendirSync>) => void,
): void {
  try {
    const dir = fsBinding.opendirSync(path);
    queueMicrotask(() => callback(null, dir));
  } catch (err) {
    queueMicrotask(() => callback(fail(err), undefined as unknown as ReturnType<typeof fsBinding.opendirSync>));
  }
}

export interface StatFs {
  type: number;
  bsize: number;
  blocks: number;
  bfree: number;
  bavail: number;
  files: number;
  ffree: number;
}

export function statfs(
  path: string,
  callback: (err: NodeJS.ErrnoException | null, stats: StatFs) => void,
): void {
  try {
    const st = fsBinding.statfsSync(path);
    queueMicrotask(() => callback(null, st));
  } catch (err) {
    queueMicrotask(() => callback(fail(err), undefined as unknown as StatFs));
  }
}

export function readv<B extends Uint8Array>(
  descriptor: number,
  buffers: readonly B[],
  at: number | null | ((err: NodeJS.ErrnoException | null, bytesRead: number, buffers: B[]) => void),
  callback?: (err: NodeJS.ErrnoException | null, bytesRead: number, buffers: B[]) => void,
): void {
  const done = typeof at === "function" ? at : callback;
  if (typeof done !== "function") throw invalidArgType("cb", "function", done);
  const pos = typeof at === "number" ? at : null;
  const held = buffers as B[];
  try {
    const n = pos === null ? fsBinding.readvSync(descriptor, held) : fsBinding.readvSync(descriptor, held, pos);
    queueMicrotask(() => done(null, n, held));
  } catch (err) {
    queueMicrotask(() => done(fail(err), 0, held));
  }
}

export interface Utf8StreamOptions {
  dest: string | number;
  append?: boolean;
  sync?: boolean;
}

export class Utf8Stream {
  private _fd: number;
  private readonly _ownsFd: boolean;
  private _closed = false;

  constructor(options: Utf8StreamOptions) {
    if (typeof options.dest === "number") {
      this._fd = options.dest;
      this._ownsFd = false;
    } else {
      this._fd = fsBinding.openSync(options.dest, options.append === false ? "w" : "a");
      this._ownsFd = true;
    }
  }

  write(data: string): boolean {
    if (this._closed) return false;
    const buf = Buffer.from(data, "utf8");
    fsBinding.writeSync(this._fd, buf, 0, buf.length, -1);
    return true;
  }

  flushSync(): void {}

  end(): void {
    if (this._closed) return;
    this._closed = true;
    if (this._ownsFd) fsBinding.closeSync(this._fd);
  }

  destroy(): void {
    this.end();
  }
}
