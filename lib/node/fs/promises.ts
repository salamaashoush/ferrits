// `node:fs/promises`: its table under `ferrits:internal/fs/promises`, with the
// streams a `FileHandle` makes and the JS-layered promise helpers.

import * as fsBinding from "ferrits:internal/fs";
import * as fspBinding from "ferrits:internal/fs/promises";
import { NodeError } from "../internal/errors.ts";
import "../internal/fs/streams.ts";

export * from "ferrits:internal/fs/promises";

export interface DisposableTempDir {
  path: string;
  remove(): Promise<void>;
  [Symbol.asyncDispose](): Promise<void>;
}

export async function mkdtempDisposable(prefix: string): Promise<DisposableTempDir> {
  const dirPath = await fspBinding.mkdtemp(prefix);
  const remove = async (): Promise<void> => {
    await fspBinding.rm(dirPath, { recursive: true, force: true });
  };
  return {
    path: dirPath,
    remove,
    async [Symbol.asyncDispose](): Promise<void> {
      await remove();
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

export interface MkstempPromiseResult<P extends string | Buffer = string> {
  path: P;
  handle: Awaited<ReturnType<typeof fspBinding.open>>;
}

export async function mkstemp(prefix: string, options: "buffer" | { encoding: "buffer" }): Promise<MkstempPromiseResult<Buffer>>;
export async function mkstemp(prefix: string, options?: BufferEncoding | MkstempOptions | null): Promise<MkstempPromiseResult<string>>;
export async function mkstemp(
  prefix: string,
  options?: BufferEncoding | "buffer" | MkstempOptions | null,
): Promise<MkstempPromiseResult<string | Buffer>> {
  const enc = typeof options === "string" ? options : options?.encoding ?? "utf8";
  for (let attempt = 0; attempt < 128; attempt++) {
    const candidate = `${prefix}${mkstempSuffix()}`;
    try {
      const handle = await fspBinding.open(candidate, "wx+");
      await handle.chmod(0o600);
      return {
        path: enc === "buffer" ? Buffer.from(candidate) : candidate,
        handle,
      };
    } catch (err) {
      const e = err as { code?: string };
      if (e && e.code === "EEXIST") continue;
      throw err;
    }
  }
  throw new NodeError("EEXIST", `file already exists, mkstemp '${prefix}XXXXXX'`);
}

export async function lchmod(_path: string, _mode: number): Promise<void> {
  throw new NodeError("ERR_METHOD_NOT_IMPLEMENTED", "The lchmod() method is not implemented");
}

export interface FileChangeInfo {
  eventType: string;
  filename: string | null;
}

export interface WatchOptions {
  persistent?: boolean;
  signal?: AbortSignal;
}

export async function* watch(
  filename: string,
  options?: WatchOptions,
): AsyncGenerator<FileChangeInfo> {
  const signal = options?.signal;
  if (signal?.aborted) {
    throw new DOMException("The operation was aborted", "AbortError");
  }
  const queue: FileChangeInfo[] = [];
  let notify: (() => void) | null = null;
  let done = false;
  let failure: Error | null = null;

  const wake = () => {
    if (notify) {
      const fn = notify;
      notify = null;
      fn();
    }
  };

  const watcher = options?.persistent === false
    ? fsBinding.watch(filename, { persistent: false }, (eventType, file) => {
        queue.push({ eventType, filename: file });
        wake();
      })
    : fsBinding.watch(filename, (eventType, file) => {
        queue.push({ eventType, filename: file });
        wake();
      });

  const onAbort = () => {
    failure = new DOMException("The operation was aborted", "AbortError");
    done = true;
    watcher.close();
    wake();
  };
  if (signal) signal.addEventListener("abort", onAbort, { once: true });

  try {
    while (true) {
      if (queue.length > 0) {
        yield queue.shift()!;
        continue;
      }
      if (failure !== null) throw failure;
      if (done) break;
      await new Promise<void>((resolve) => {
        notify = resolve;
      });
    }
  } finally {
    if (signal) signal.removeEventListener("abort", onAbort);
    watcher.close();
  }
}
