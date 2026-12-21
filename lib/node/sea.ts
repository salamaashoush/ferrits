// `node:sea` — Node.js Single Executable Application API.
// Ferrits binaries are compiled AOT, not Node SEA bundles; matching Node's
// behavior outside a SEA context: `isSea()` returns `false` and asset lookups
// throw `ERR_NOT_IN_SINGLE_EXECUTABLE_APPLICATION`.

import { NodeError } from "./internal/errors.ts";

function notInSea(): NodeError {
  return new NodeError(
    "ERR_NOT_IN_SINGLE_EXECUTABLE_APPLICATION",
    "Operation cannot be invoked when not in a single-executable application",
  );
}

export function isSea(): boolean {
  return false;
}

export function getAssetKeys(): string[] {
  throw notInSea();
}

export function getRawAsset(_key: string): ArrayBuffer {
  throw notInSea();
}

export function getAsset(_key: string): ArrayBuffer;
export function getAsset(_key: string, _encoding: string): string;
export function getAsset(_key: string, _encoding?: string): ArrayBuffer | string {
  throw notInSea();
}

export function getAssetAsBlob(_key: string, _options?: { type?: string }): Blob {
  throw notInSea();
}
