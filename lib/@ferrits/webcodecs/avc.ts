// What Chrome puts in front of an H.264 decoder for a stream in the AVC
// format: `AVCDecoderConfigurationRecord::Parse` for the description, and
// `H264ToAnnexBBitstreamConverter`, which turns each chunk's
// length-prefixed units into Annex B and puts the parameter sets in front
// of the first chunk after a configure or a flush.

// The parts of an avcC the converter reads.
export interface AvcConfig {
  lengthSize: number;
  sps: Uint8Array[];
  pps: Uint8Array[];
}

// `ParseInternal`: null where a page answers "Failed to parse avcC.".
export function parseAvcC(bytes: Uint8Array): AvcConfig | null {
  let at = 0;
  const u8 = (): number => (at < bytes.length ? bytes[at++]! : -1);
  const u16 = (): number => {
    if (at + 2 > bytes.length) return -1;
    const v = (bytes[at]! << 8) | bytes[at + 1]!;
    at += 2;
    return v;
  };
  const vec = (n: number): Uint8Array | null => {
    if (n < 0 || at + n > bytes.length) return null;
    const v = bytes.slice(at, at + n);
    at += n;
    return v;
  };
  if (u8() !== 1) return null;
  if (u8() < 0 || u8() < 0 || u8() < 0) return null;
  const lengthByte = u8();
  if (lengthByte < 0) return null;
  const lengthSize = (lengthByte & 3) + 1;
  if (lengthSize === 3) return null;
  const spsByte = u8();
  if (spsByte < 0) return null;
  const sps: Uint8Array[] = [];
  for (let i = 0; i < (spsByte & 0x1f); i++) {
    const v = vec(u16());
    if (v === null || v.length === 0) return null;
    sps.push(v);
  }
  const ppsCount = u8();
  if (ppsCount < 0) return null;
  const pps: Uint8Array[] = [];
  for (let i = 0; i < ppsCount; i++) {
    const v = vec(u16());
    if (v === null) return null;
    pps.push(v);
  }
  return { lengthSize, sps, pps };
}

// `IsAccessUnitBoundaryNal`.
function boundary(type: number): boolean {
  return type === 6 || type === 7 || type === 8 || type === 9 || (type >= 14 && type <= 18);
}

// A parameter set without its trailing zeros, which is empty for one that
// was nothing else and fails the conversion.
function trimmed(set: Uint8Array): number {
  let n = set.length;
  while (n > 0 && set[n - 1] === 0) n--;
  return n;
}

// The converter, whose one piece of state is whether the next unit starts an
// access unit, which takes an extra zero byte before its start code.
export class AnnexB {
  _first = true;

  constructor(readonly config: AvcConfig) {}

  // `CalculateNeededOutputBufferSize`, 0 where the chunk does not split into
  // units.
  size(input: Uint8Array, withConfig: boolean): number {
    if (input.length === 0) return 0;
    const width = this.config.lengthSize;
    let size = 0;
    if (withConfig) {
      for (const s of this.config.sps) size += 4 + s.length;
      for (const p of this.config.pps) size += 4 + p.length;
    }
    let first = this._first, at = 0;
    while (at < input.length) {
      if (input.length - at < width) return 0;
      let length = 0;
      for (let i = 0; i < width; i++) length = length * 256 + input[at++]!;
      if (length === 0 || at === input.length) break;
      if (length > input.length - at) return 0;
      const type = input[at]! & 0x1f;
      if (first || boundary(type)) {
        size += 1;
        first = false;
      }
      size += 3 + length;
      at += length;
    }
    return size;
  }

  // `ConvertNalUnitStreamToByteStream` into a buffer of `size`, null where it
  // fails.
  convert(input: Uint8Array, withConfig: boolean, size: number): Uint8Array | null {
    if (input.length === 0 || size === 0) return null;
    const out = new Uint8Array(size);
    const width = this.config.lengthSize;
    let w = 0, at = 0, count = 0, config = withConfig;
    while (at < input.length) {
      let length = 0;
      for (let i = width; i > 0 && at < input.length; i--) length = length * 256 + input[at++]!;
      if (length === 0 || at === input.length) break;
      if (length > input.length - at) return null;
      const type = input[at]! & 0x1f;
      count++;
      if (config && (type !== 9 || count > 1)) {
        for (const set of [...this.config.sps, ...this.config.pps]) {
          const n = trimmed(set);
          if (n === 0 || size - w < 4 + n) return null;
          out[w++] = 0;
          out[w++] = 0;
          out[w++] = 0;
          out[w++] = 1;
          out.set(set.subarray(0, n), w);
          w += n;
        }
        config = false;
      }
      const code = this._first ? 4 : 3;
      if (w + code + length > size) return null;
      if (boundary(type)) this._first = true;
      if (this._first) {
        out[w++] = 0;
        this._first = false;
      }
      out[w++] = 0;
      out[w++] = 0;
      out[w++] = 1;
      out.set(input.subarray(at, at + length), w);
      w += length;
      at += length;
    }
    return w === 0 ? null : out.subarray(0, w);
  }
}
