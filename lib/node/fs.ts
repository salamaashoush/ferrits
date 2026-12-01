// `node:fs`: the table under `tsllvm:internal/fs` is the binding, as
// `internalBinding("fs")` is under node's `lib/fs.js`, and what node writes
// in JavaScript over it is here. Every name this file does not declare is the
// table's.

import * as fd from "tsllvm:internal/fd";
import * as fsBinding from "tsllvm:internal/fs";
import * as fspBinding from "tsllvm:internal/fs/promises";
import { invalidArgType } from "./internal/errors.ts";

export * from "tsllvm:internal/fs";
export { ReadStream, WriteStream, createReadStream, createWriteStream } from "./internal/fs/streams.ts";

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
