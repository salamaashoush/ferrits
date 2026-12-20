// `VideoColorSpace`: four fields, each of which may be unknown, and what a
// frame's colour space answers when it is read back.

import { enumMember } from "./idl.ts";

export type VideoColorPrimaries = "bt709" | "bt470bg" | "smpte170m" | "bt2020" | "smpte432";
export type VideoTransferCharacteristics = "bt709" | "smpte170m" | "iec61966-2-1" | "linear" | "pq" | "hlg";
export type VideoMatrixCoefficients = "rgb" | "bt709" | "bt470bg" | "smpte170m" | "bt2020-ncl";

export interface VideoColorSpaceInit {
  primaries?: VideoColorPrimaries | null;
  transfer?: VideoTransferCharacteristics | null;
  matrix?: VideoMatrixCoefficients | null;
  fullRange?: boolean | null;
}

const PRIMARIES: VideoColorPrimaries[] = ["bt709", "bt470bg", "smpte170m", "bt2020", "smpte432"];
const TRANSFERS: VideoTransferCharacteristics[] = ["bt709", "smpte170m", "iec61966-2-1", "linear", "pq", "hlg"];
const MATRICES: VideoMatrixCoefficients[] = ["rgb", "bt709", "bt470bg", "smpte170m", "bt2020-ncl"];

// The members read the way Web IDL reads a dictionary, in code point order,
// so a string an enum does not list is refused under the prefix of whatever
// took the dictionary.
function checkInit(init: VideoColorSpaceInit, prefix: string): void {
  const dict = "VideoColorSpaceInit";
  const p = init.primaries ?? null;
  const t = init.transfer ?? null;
  const m = init.matrix ?? null;
  if (m !== null) enumMember(m, MATRICES, "matrix", dict, "VideoMatrixCoefficients", prefix);
  if (p !== null) enumMember(p, PRIMARIES, "primaries", dict, "VideoColorPrimaries", prefix);
  if (t !== null) enumMember(t, TRANSFERS, "transfer", dict, "VideoTransferCharacteristics", prefix);
}

export class VideoColorSpace {
  readonly _primaries: VideoColorPrimaries | null;
  readonly _transfer: VideoTransferCharacteristics | null;
  readonly _matrix: VideoMatrixCoefficients | null;
  readonly _fullRange: boolean | null;

  constructor(init: VideoColorSpaceInit = {}) {
    checkInit(init, "Failed to construct 'VideoColorSpace': ");
    this._primaries = init.primaries ?? null;
    this._transfer = init.transfer ?? null;
    this._matrix = init.matrix ?? null;
    this._fullRange = init.fullRange ?? null;
  }

  get primaries(): VideoColorPrimaries | null { return this._primaries; }
  get transfer(): VideoTransferCharacteristics | null { return this._transfer; }
  get matrix(): VideoMatrixCoefficients | null { return this._matrix; }
  get fullRange(): boolean | null { return this._fullRange; }

  // A dictionary's members come out in code point order, whatever order the
  // interface declares its attributes in.
  toJSON(): VideoColorSpaceInit {
    return { fullRange: this._fullRange, matrix: this._matrix, primaries: this._primaries, transfer: this._transfer };
  }
}

export function colorSpaceOf(init: VideoColorSpaceInit, prefix: string): VideoColorSpace {
  checkInit(init, prefix);
  return new VideoColorSpace(init);
}
