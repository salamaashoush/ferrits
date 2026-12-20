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
