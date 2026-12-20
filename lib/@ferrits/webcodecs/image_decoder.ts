// `ImageDecoder`, `ImageTrackList` and `ImageTrack`: Blink's
// `ImageDecoderExternal` over `runtime/image_decode.c`, which is its
// `ImageDecoderCore` and each format's decoder. What is here is the promise
// and track bookkeeping, in Chrome's order; what a frame is and when a
// decode fails is decided in C.
//
// A page's core runs on a thread pool and answers in a task on the page's
// thread. Here it runs in a task of its own, `setImmediate`, which keeps the
// order a page sees: metadata before the decodes asked for after it, and
// every answer after the call that asked.

import * as raw from "ferrits:webcodecs/raw";

import { type AllowSharedBufferSource, domException } from "./buffers.ts";
import { enforceRange, enumMember } from "./idl.ts";
import { VideoColorSpace, type VideoColorPrimaries, type VideoMatrixCoefficients,
  type VideoTransferCharacteristics } from "./color_space.ts";
import { FORMATS, VideoFrame } from "./video_frame.ts";

export type ImageBufferSource = AllowSharedBufferSource;

export interface ImageDecoderInit {
  type: string;
  data: ImageBufferSource;
  colorSpaceConversion?: "none" | "default";
  desiredWidth?: number;
  desiredHeight?: number;
  preferAnimation?: boolean;
  transfer?: ArrayBuffer[];
}

export interface ImageDecodeOptions {
  frameIndex?: number;
  completeFramesOnly?: boolean;
}

export interface ImageDecodeResult {
  image: VideoFrame;
  complete: boolean;
}

const CONSTRUCT = "Failed to construct 'ImageDecoder': ";
const U32 = 4294967295;

// `runtime/image_decode.h`'s numbering.
const JPEG = 1;
const PNG = 2;
// `ImageDecoder::AnimationOption`.
const PREFER_ANIMATION = 1;
const PREFER_STILL = 2;
// Blink's `kAnimationNone` and `kAnimationLoopOnce`.
const ANIMATION_NONE = -2;
const ANIMATION_LOOP_ONCE = 0;
const ANIMATION_LOOP_INFINITE = -1;
// `ImageDecoderCore::Status`.
const OK = 0;
const NO_IMAGE = 1;
const INDEX_ERROR = 2;

// What `imageMetadata` and `imageDecode` write, in `image_decode.c`'s order.
const MD_FAILED = 0, MD_HAS_SIZE = 1, MD_FRAME_COUNT = 2, MD_REPETITION = 3, MD_BOTH = 4, MD_COMPLETE = 5;
const MD_COUNT = 6;
const FD_FORMAT = 0, FD_CODED_W = 1, FD_CODED_H = 2, FD_OFFSET = 3, FD_STRIDE = 6, FD_TIMESTAMP = 9;
const FD_DURATION = 10, FD_ROTATION = 11, FD_FLIP = 12, FD_PRIMARIES = 13, FD_TRANSFER = 14, FD_MATRIX = 15;
const FD_RANGE = 16, FD_COMPLETE = 17;
const FD_COUNT = 18;

const PRIMARIES: (VideoColorPrimaries | null)[] = [null, "bt709", "bt470bg", "smpte170m", "bt2020", "smpte432"];
const TRANSFERS: (VideoTransferCharacteristics | null)[] =
  [null, "bt709", "smpte170m", "iec61966-2-1", "linear", "pq", "hlg"];
const MATRICES: (VideoMatrixCoefficients | null)[] = [null, "rgb", "bt709", "bt470bg", "smpte170m", "bt2020-ncl"];
// `video_frame.h`'s numbering, which is the enums' order above.

// `MimeUtil::IsSupportedImageMimeType`'s list, lower case, and the decoder
// `ImageDecoder::CreateByMimeType` makes for each.
function decoderOf(type: string): number {
  switch (type) {
    case "image/jpeg":
    case "image/pjpeg":
    case "image/jpg":
      return JPEG;
    case "image/png":
    case "image/x-png":
    case "image/apng":
      return PNG;
    default:
      return 0;
  }
}

// `IsTypeSupportedInternal`: ASCII, a type the decoder knows, and not an
// icon, which `ImageDecoder` refuses though an `<img>` takes one.
function supported(type: string): boolean {
  for (let i = 0; i < type.length; i++) if (type.charCodeAt(i) > 127) return false;
  const lower = asciiLower(type);
  if (lower === "image/x-icon" || lower === "image/vnd.microsoft.icon") return false;
  return decoderOf(lower) !== 0;
}

function asciiLower(s: string): string {
  let out = "";
  for (let i = 0; i < s.length; i++) {
    const c = s.charCodeAt(i);
    out += c >= 65 && c <= 90 ? String.fromCharCode(c + 32) : s[i]!;
  }
  return out;
}

function unsupported(type: string): DOMException {
  return domException("NotSupportedError", `The provided image type (${type}) is not supported`);
}

// A promise and the two halves that settle it, which is Blink's
// `ScriptPromiseProperty`: marked handled, so one nobody reads never
// reports itself.
class Property {
  promise: Promise<void>;
  resolve: () => void = () => {};
  reject: (e: DOMException) => void = () => {};
  settled = false;

  constructor() {
    this.promise = new Promise<void>((resolve, reject) => {
      this.resolve = resolve;
      this.reject = reject;
    });
    this.promise.catch(() => {});
  }

  resolveWithUndefined(): void {
    if (this.settled) return;
    this.settled = true;
    this.resolve();
  }

  rejectWith(e: DOMException): void {
    if (this.settled) return;
    this.settled = true;
    this.reject(e);
  }
}

export class ImageTrack {
  _list: ImageTrackList | null;
  _id: number;
  _frameCount: number;
  _repetitionCount: number;
  _selected: boolean;

  constructor(list: ImageTrackList, id: number, frameCount: number, repetitionCount: number, selected: boolean) {
    this._list = list;
    this._id = id;
    this._frameCount = frameCount;
    this._repetitionCount = repetitionCount;
    this._selected = selected;
  }

  get frameCount(): number { return this._frameCount; }

  get animated(): boolean { return this._frameCount > 1 || this._repetitionCount !== ANIMATION_NONE; }

  get repetitionCount(): number {
    if (this._repetitionCount === ANIMATION_NONE || this._repetitionCount === ANIMATION_LOOP_ONCE) return 0;
    if (this._repetitionCount === ANIMATION_LOOP_INFINITE) return Infinity;
    // `unrestricted float`.
    return Math.fround(this._repetitionCount);
  }

  get selected(): boolean { return this._selected; }

  set selected(selected: boolean) {
    if (selected === this._selected) return;
    this._selected = selected;
    // A track whose list is gone may still be held by the program, and
    // then this does nothing more.
    const list = this._list;
    if (list !== null) list._selectionChanged(this._id);
  }

  _update(frameCount: number, repetitionCount: number): void {
    this._frameCount = frameCount;
    this._repetitionCount = repetitionCount;
  }
}

export class ImageTrackList {
  _decoder: ImageDecoder | null;
  _tracks: ImageTrack[] = [];
  _selectedId = -1;
  _ready = new Property();

  constructor(decoder: ImageDecoder) { this._decoder = decoder; }

  get ready(): Promise<void> { return this._ready.promise; }
  get length(): number { return this._tracks.length; }
  get selectedIndex(): number { return this._selectedId; }
  get selectedTrack(): ImageTrack | null { return this._selectedId < 0 ? null : this._tracks[this._selectedId]!; }

  _empty(): boolean { return this._tracks.length === 0; }

  _tracksReady(e: DOMException | null): void {
    if (e === null) this._ready.resolveWithUndefined();
    else this._ready.rejectWith(e);
  }

  _add(frameCount: number, repetitionCount: number, selected: boolean): void {
    if (selected) this._selectedId = this._tracks.length;
    this._tracks.push(new ImageTrack(this, this._tracks.length, frameCount, repetitionCount, selected));
  }

  _selectionChanged(index: number): void {
    if (this._selectedId >= 0) this._tracks[this._selectedId]!._selected = false;
    this._selectedId = this._tracks[index]!._selected ? index : -1;
    const decoder = this._decoder;
    if (decoder !== null) decoder._updateSelectedTrack();
  }

  _disconnect(): void {
    for (const track of this._tracks) track._list = null;
    this._decoder = null;
    this._selectedId = -1;
    this._tracks = [];
  }
}

class DecodeRequest {
  resolve: (result: ImageDecodeResult) => void = () => {};
  reject: (e: Error) => void = () => {};
  promise: Promise<ImageDecodeResult>;
  frameIndex: number;
  completeFramesOnly: boolean;
  pending = false;
  aborted = false;
  result: ImageDecodeResult | null = null;
  exception: Error | null = null;
  rangeError: string | null = null;

  constructor(frameIndex: number, completeFramesOnly: boolean) {
    this.frameIndex = frameIndex;
    this.completeFramesOnly = completeFramesOnly;
    this.promise = new Promise<ImageDecodeResult>((resolve, reject) => {
      this.resolve = resolve;
      this.reject = reject;
    });
  }

  isFinal(): boolean { return this.result !== null || this.exception !== null || this.rangeError !== null; }
}

export class ImageDecoder {
  _type: string;
  _tracks: ImageTrackList;
  _completed = new Property();
  _codec: MediaValue | null = null;
  _closed = false;
  _failed = false;
  _dataComplete = false;
  _preferAnimation: boolean | null = null;
  _animation = 0;
  _pending: DecodeRequest[] = [];
  _submitted = 0;
  // Bumped where Blink invalidates its weak pointers, so an answer to a
  // request made before a reset or a track change is dropped.
  _generation = 0;
  _metadataGeneration = 0;
  _meta = new Float64Array(FD_COUNT);

  constructor(init: ImageDecoderInit) {
    const type = init.type;
    const conversion = init.colorSpaceConversion !== undefined
      ? enumMember(init.colorSpaceConversion, ["none", "default"], "colorSpaceConversion", "ImageDecoderInit",
          "ColorSpaceConversion", CONSTRUCT)
      : "default";
    const desiredWidth = init.desiredWidth !== undefined
      ? enforceRange(init.desiredWidth, "desiredWidth", "ImageDecoderInit", "unsigned long", 0, U32, CONSTRUCT)
      : -1;
    const desiredHeight = init.desiredHeight !== undefined
      ? enforceRange(init.desiredHeight, "desiredHeight", "ImageDecoderInit", "unsigned long", 0, U32, CONSTRUCT)
      : -1;
    this._tracks = new ImageTrackList(this);
    this._completed.promise.catch(() => {});
    this._type = asciiLower(type);
    if (!supported(this._type)) {
      this._tracks._tracksReady(unsupported(this._type));
      return;
    }
    if (init.preferAnimation !== undefined) {
      this._preferAnimation = init.preferAnimation;
      this._animation = init.preferAnimation ? PREFER_ANIMATION : PREFER_STILL;
    }
    const bytes = viewOf(init.data);
    checkTransfer(init.transfer);
    // The decoder copies the bytes before the transfer list is detached,
    // which is the one copy a page makes where it was not handed the buffer.
    const wide = desiredWidth >= 0 && desiredHeight >= 0;
    const codec = bytes.byteLength === 0 ? null : raw.imageDecoder(decoderOf(this._type),
      conversion === "none" ? 1 : 0, this._animation, wide ? desiredWidth : 0, wide ? desiredHeight : 0);
    if (codec !== null) raw.imageAppend(codec, bytes, 1);
    if (init.transfer !== undefined) for (const buffer of init.transfer) buffer.transfer();
    if (codec === null) throw new TypeError(`${CONSTRUCT}No image data provided`);
    this._codec = codec;
    this._dataComplete = true;
    this._completed.resolveWithUndefined();
    this._decodeMetadata();
  }

  static isTypeSupported(type: string): Promise<boolean> {
    return Promise.resolve(supported(type));
  }

  get type(): string { return this._type; }
  get complete(): boolean { return this._dataComplete; }
  get completed(): Promise<void> { return this._completed.promise; }
  get tracks(): ImageTrackList { return this._tracks; }

  decode(options?: ImageDecodeOptions): Promise<ImageDecodeResult> {
    const prefix = "Failed to execute 'decode' on 'ImageDecoder': ";
    const frameIndex = options !== undefined && options.frameIndex !== undefined
      ? enforceRange(options.frameIndex, "frameIndex", "ImageDecodeOptions", "unsigned long", 0, U32, prefix)
      : 0;
    const completeFramesOnly = options !== undefined && options.completeFramesOnly !== undefined
      ? options.completeFramesOnly
      : true;
    if (this._closed) {
      return Promise.reject(domException("InvalidStateError", "The decoder has been closed."));
    }
    if (this._codec === null) return Promise.reject(unsupported(this._type));
    if (!this._tracks._empty() && this._tracks.selectedTrack === null) {
      return Promise.reject(domException("InvalidStateError", "No selected track."));
    }
    const request = new DecodeRequest(frameIndex, completeFramesOnly);
    this._pending.push(request);
    this._maybeSatisfyPendingDecodes();
    return request.promise;
  }

  reset(): void { this._reset(domException("AbortError", "Aborted by reset.")); }

  _reset(exception: DOMException): void {
    this._submitted = 0;
    this._generation++;
    const pending = this._pending;
    this._pending = [];
    for (const request of pending) {
      request.aborted = true;
      request.reject(exception);
    }
  }

  close(): void {
    if (this._closed) return;
    const exception = domException("AbortError", this._failed ? "Aborted by close." : "Aborted by failure.");
    if (!this._failed && this._codec !== null && this._tracks._empty()) this._tracks._tracksReady(exception);
    if (!this._dataComplete) this._completed.rejectWith(exception);
    this._closeInternal(exception);
  }

  _closeInternal(exception: DOMException): void {
    this._reset(exception);
    this._metadataGeneration++;
    this._codec = null;
    this._tracks._disconnect();
    this._type = "";
    this._closed = true;
  }

  _updateSelectedTrack(): void {
    this._reset(domException("AbortError", "Aborted by track change"));
    this._metadataGeneration++;
    const codec = this._codec;
    if (codec === null) return;
    const track = this._tracks.selectedTrack;
    if (track === null) {
      raw.imageClear(codec);
      return;
    }
    this._animation = track.animated ? PREFER_ANIMATION : PREFER_STILL;
    raw.imageReinitialize(codec, this._animation);
    this._decodeMetadata();
    this._maybeSatisfyPendingDecodes();
  }

  _decodeMetadata(): void {
    const generation = this._metadataGeneration;
    setImmediate(() => {
      const codec = this._codec;
      if (generation !== this._metadataGeneration || codec === null) return;
      const meta = new Float64Array(MD_COUNT);
      raw.imageMetadata(codec, meta);
      this._onMetadata(meta);
    });
  }

  _onMetadata(meta: Float64Array): void {
    const dataComplete = meta[MD_COMPLETE] !== 0;
    const didComplete = !this._dataComplete && dataComplete;
    this._dataComplete = dataComplete;
    if (didComplete) this._completed.resolveWithUndefined();
    if (meta[MD_FAILED] !== 0 || this._failed) {
      this._setFailed();
      return;
    }
    if (meta[MD_HAS_SIZE] === 0) return;
    let frameCount = meta[MD_FRAME_COUNT]!;
    let repetitionCount = meta[MD_REPETITION]!;
    const tracks = this._tracks;
    if (!tracks._empty()) {
      tracks.selectedTrack!._update(frameCount, repetitionCount);
      if (didComplete) this._maybeSatisfyPendingDecodes();
      return;
    }
    if (meta[MD_BOTH] !== 0) {
      // Animation is the default; a program that prefers the still image
      // gets it selected, and the animated track says nothing of its frames.
      let selected = 1;
      if (this._preferAnimation !== null) {
        selected = this._preferAnimation ? 1 : 0;
        if (!this._preferAnimation) {
          frameCount = 0;
          repetitionCount = ANIMATION_LOOP_ONCE;
        }
      }
      tracks._add(1, ANIMATION_NONE, selected === 0);
      tracks._add(frameCount, repetitionCount, selected === 1);
    } else {
      tracks._add(frameCount, repetitionCount, true);
    }
    tracks._tracksReady(null);
    if (didComplete) this._maybeSatisfyPendingDecodes();
  }

  _setFailed(): void {
    if (this._failed) return;
    this._failed = true;
    this._generation++;
    if (this._tracks._empty()) {
      this._tracks._tracksReady(domException("InvalidStateError", "Failed to retrieve track metadata."));
    }
    this._maybeSatisfyPendingDecodes();
    this.close();
  }

  _maybeSatisfyPendingDecodes(): void {
    for (const request of this._pending) {
      if (this._failed) {
        request.exception = domException("EncodingError", `Failed to decode frame at index ${request.frameIndex}`);
        continue;
      }
      if (request.pending || request.isFinal()) continue;
      // With the data incomplete, one at a time, since whether a request
      // can be satisfied is not known yet and none is answered out of order.
      if (!this._dataComplete && this._submitted > 0) break;
      request.pending = true;
      this._submitted++;
      this._submit(request);
    }
    const kept: DecodeRequest[] = [];
    const done: DecodeRequest[] = [];
    for (const request of this._pending) (request.isFinal() ? done : kept).push(request);
    this._pending = kept;
    for (const request of done) {
      if (request.exception !== null) request.reject(request.exception);
      else if (request.rangeError !== null) request.reject(new RangeError(request.rangeError));
      else request.resolve(request.result!);
    }
  }

  _submit(request: DecodeRequest): void {
    const generation = this._generation;
    setImmediate(() => {
      const codec = this._codec;
      if (generation !== this._generation || codec === null || request.aborted) return;
      const meta = this._meta;
      const status = raw.imageDecode(codec, request.frameIndex, request.completeFramesOnly ? 1 : 0, meta);
      const frame = status === OK ? this._frame(codec, meta) : null;
      this._onDecodeReady(request, status, frame, meta[FD_COMPLETE] !== 0);
    });
  }

  _onDecodeReady(request: DecodeRequest, status: number, frame: VideoFrame | null, complete: boolean): void {
    this._submitted--;
    if ((status !== OK && status !== NO_IMAGE && status !== INDEX_ERROR) || this._failed) {
      if (frame !== null) frame.close();
      this._setFailed();
      return;
    }
    request.pending = false;
    if (status === INDEX_ERROR) {
      const count = this._tracks.selectedTrack!.frameCount;
      request.rangeError = `The frame index provided (${request.frameIndex}) is outside the range [0, ${count}).`;
      this._maybeSatisfyPendingDecodes();
      return;
    }
    if (status === NO_IMAGE) {
      if (this._dataComplete) {
        request.rangeError =
          `Unexpected end of image. Request for frame index ${request.frameIndex} can't be satisfied.`;
      }
      this._maybeSatisfyPendingDecodes();
      return;
    }
    request.result = { image: frame!, complete };
    this._maybeSatisfyPendingDecodes();
  }

  // The frame `imageDecode` described, over the decoder's own bytes.
  _frame(codec: MediaValue, meta: Float64Array): VideoFrame {
    const bytes = raw.imageTake(codec);
    const format = FORMATS[meta[FD_FORMAT]!]!;
    const width = meta[FD_CODED_W]!, height = meta[FD_CODED_H]!;
    const rgb = format === "BGRA" || format === "BGRX";
    const duration = meta[FD_DURATION]!;
    const color = meta[FD_PRIMARIES] !== 0 || meta[FD_TRANSFER] !== 0 || meta[FD_MATRIX] !== 0
      ? new VideoColorSpace({
        primaries: PRIMARIES[meta[FD_PRIMARIES]!] ?? null,
        transfer: TRANSFERS[meta[FD_TRANSFER]!] ?? null,
        matrix: MATRICES[meta[FD_MATRIX]!] ?? null,
        fullRange: meta[FD_RANGE] === 2 ? true : meta[FD_RANGE] === 1 ? false : null,
      }).toJSON()
      : undefined;
    return new VideoFrame(bytes, {
      format,
      codedWidth: width,
      codedHeight: height,
      timestamp: meta[FD_TIMESTAMP]!,
      duration: duration >= 0 ? duration : undefined,
      layout: rgb
        ? [{ offset: 0, stride: meta[FD_STRIDE]! }]
        : [
          { offset: meta[FD_OFFSET]!, stride: meta[FD_STRIDE]! },
          { offset: meta[FD_OFFSET + 1]!, stride: meta[FD_STRIDE + 1]! },
          { offset: meta[FD_OFFSET + 2]!, stride: meta[FD_STRIDE + 2]! },
        ],
      rotation: meta[FD_ROTATION]!,
      flip: meta[FD_FLIP] !== 0,
      colorSpace: color,
      transfer: [bytes.buffer as ArrayBuffer],
    });
  }
}

// The bytes the data holds, none where its buffer is detached.
function viewOf(data: ImageBufferSource): Uint8Array {
  if (data instanceof ArrayBuffer) return data.detached ? new Uint8Array(0) : new Uint8Array(data);
  if (data instanceof SharedArrayBuffer) return new Uint8Array(data);
  const v = data as ArrayBufferView;
  const storage = v.buffer;
  if (storage instanceof ArrayBuffer && storage.detached) return new Uint8Array(0);
  return new Uint8Array(storage, v.byteOffset, v.byteLength);
}

// `TransferArrayBufferForSpan`'s check, before anything is detached: no
// buffer detached already and none twice.
function checkTransfer(list: ArrayBuffer[] | undefined): void {
  if (list === undefined) return;
  for (let i = 0; i < list.length; i++) {
    const buffer = list[i]!;
    if (buffer.detached) throw domException("DataCloneError", `${CONSTRUCT}Cannot detach ArrayBuffer`);
    for (let j = 0; j < i; j++) {
      if (list[j] === buffer) {
        throw domException("DataCloneError", `${CONSTRUCT}Duplicate ArrayBuffers in the transfer list`);
      }
    }
  }
}
