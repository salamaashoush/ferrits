// A `BufferSource` read as bytes, and the transfer list Web IDL checks it
// against.

export type AllowSharedBufferSource = ArrayBuffer | SharedArrayBuffer | ArrayBufferView;

export function bytesOf(data: AllowSharedBufferSource): Uint8Array | null {
  if (data instanceof ArrayBuffer) return data.detached ? null : new Uint8Array(data);
  if (data instanceof SharedArrayBuffer) return new Uint8Array(data);
  const view = data as ArrayBufferView;
  const storage = view.buffer;
  if (storage instanceof ArrayBuffer) {
    if (storage.detached) return null;
    return new Uint8Array(storage, view.byteOffset, view.byteLength);
  }
  return new Uint8Array(storage as SharedArrayBuffer, view.byteOffset, view.byteLength);
}

export function domException(name: string, message: string): DOMException {
  return new DOMException(message, name);
}

// `init.transfer`, which Chrome detaches after reading what it needs: the
// same buffer twice is a `DataCloneError`, and so is one already detached.
export function transfer(list: ArrayBuffer[] | undefined, prefix: string): void {
  if (list === undefined) return;
  for (let i = 0; i < list.length; i++) {
    const buffer = list[i]!;
    for (let j = 0; j < i; j++) {
      if (list[j] === buffer) {
        throw domException("DataCloneError", `${prefix}Duplicate ArrayBuffers in the transfer list.`);
      }
    }
    if (buffer.detached) {
      throw domException("DataCloneError", `${prefix}ArrayBuffer at index ${i} is already detached.`);
    }
  }
  for (const buffer of list) buffer.transfer();
}
