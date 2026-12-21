// `node:zlib`, from node's `lib/zlib.js`: each stream a `Transform` over an
// engine handle, `Handle`, written into a step at a time, and the
// one-shot names over the same algorithms.
//
// The binding is `ferrits:internal/zlib`, which is `runtime/zlib.c`. A step
// runs on the loop thread and its callback on a later turn of the loop, where
// node sends the step to the pool and calls back when the pool answers; see
// the engine there for why. A later turn rather than a tick: a `for await`
// over the stream reads each chunk in a promise reaction, which runs after
// every tick, and a failure a tick behind the chunk destroyed the stream
// before the loop had read it.
// The whole-input names that need nothing only a stream has run as one call
// over the whole input, on this thread or on the pool's, and answer what the
// stream would have.

import * as binding from "ferrits:internal/zlib";
import * as fsBinding from "ferrits:internal/fs";
import { Transform, eos, getHighWaterMark } from "./stream.ts";
import type { TransformCallback, TransformOptions } from "./stream.ts";
import { NodeError, NodeRangeError, invalidArgType, outOfRange } from "./internal/errors.ts";

export {
  adler32,
  brotliCompress,
  brotliCompressSync,
  brotliDecompress,
  brotliDecompressSync,
  createBrotliCompress,
  createBrotliDecompress,
  createZstdCompress,
  createZstdDecompress,
  zstdCompress,
  zstdCompressSync,
  zstdDecompress,
  zstdDecompressSync,
} from "ferrits:internal/zlib";

type Callback = (err?: Error | null) => void;
type Handle = ReturnType<typeof binding.open>;
export type InputType = string | ArrayBuffer | ArrayBufferView;
export type CompressCallback = (error: Error | null, result: Buffer) => void;

export interface ZlibOptions {
  flush?: number | undefined;
  finishFlush?: number | undefined;
  chunkSize?: number | undefined;
  windowBits?: number | undefined;
  level?: number | undefined;
  memLevel?: number | undefined;
  strategy?: number | undefined;
  dictionary?: ArrayBufferView | ArrayBuffer | undefined;
  info?: boolean | undefined;
  maxOutputLength?: number | undefined;
  rejectGarbageAfterEnd?: boolean | undefined;
}

// What the stream underneath reads of the same object: node hands the whole of
// it to `Transform`, whose options none of `ZlibOptions` declares.
interface StreamOptions extends ZlibOptions {
  highWaterMark?: number | undefined;
  readableHighWaterMark?: number | undefined;
  writableHighWaterMark?: number | undefined;
  encoding?: BufferEncoding | undefined;
  objectMode?: boolean | undefined;
  writableObjectMode?: boolean | undefined;
  decodeStrings?: boolean | undefined;
  emitClose?: boolean | undefined;
  autoDestroy?: boolean | undefined;
  allowHalfOpen?: boolean | undefined;
  signal?: AbortSignal | undefined;
}

// The stream's options out of a zlib one, as node passes them on: the marks
// and the switches, with what would make a chunk anything but a `Buffer` put
// back.
function streamOptions(opts: ZlibOptions | null | undefined): TransformOptions<Buffer, Buffer> {
  if (!opts) return { autoDestroy: true };
  const o = opts as StreamOptions;
  return {
    autoDestroy: o.autoDestroy ?? true,
    highWaterMark: o.highWaterMark,
    readableHighWaterMark: o.readableHighWaterMark,
    writableHighWaterMark: o.writableHighWaterMark,
    emitClose: o.emitClose,
    allowHalfOpen: o.allowHalfOpen,
    signal: o.signal,
  };
}

// ------------------------------------------------------------- constants

const Z_NO_FLUSH_ = 0;
const Z_PARTIAL_FLUSH_ = 1;
const Z_SYNC_FLUSH_ = 2;
const Z_FULL_FLUSH_ = 3;
const Z_FINISH_ = 4;
const Z_BLOCK_ = 5;
const Z_DEFAULT_COMPRESSION_ = -1;
const Z_DEFAULT_STRATEGY_ = 0;
const Z_FIXED_ = 4;
const Z_MIN_WINDOWBITS_ = 8;
const Z_MAX_WINDOWBITS_ = 15;
const Z_DEFAULT_WINDOWBITS_ = 15;
const Z_MIN_CHUNK_ = 64;
const Z_DEFAULT_CHUNK_ = 16384;
const Z_MIN_MEMLEVEL_ = 1;
const Z_MAX_MEMLEVEL_ = 9;
const Z_DEFAULT_MEMLEVEL_ = 8;
const Z_MIN_LEVEL_ = -1;
const Z_MAX_LEVEL_ = 9;
const kMaxLength = 9007199254740991;

export const DEFLATE = 1;
export const INFLATE = 2;
export const GZIP = 3;
export const GUNZIP = 4;
export const DEFLATERAW = 5;
export const INFLATERAW = 6;
export const UNZIP = 7;

export const constants = {
  Z_NO_FLUSH: 0,
  Z_PARTIAL_FLUSH: 1,
  Z_SYNC_FLUSH: 2,
  Z_FULL_FLUSH: 3,
  Z_FINISH: 4,
  Z_BLOCK: 5,
  Z_OK: 0,
  Z_STREAM_END: 1,
  Z_NEED_DICT: 2,
  Z_ERRNO: -1,
  Z_STREAM_ERROR: -2,
  Z_DATA_ERROR: -3,
  Z_MEM_ERROR: -4,
  Z_BUF_ERROR: -5,
  Z_VERSION_ERROR: -6,
  Z_NO_COMPRESSION: 0,
  Z_BEST_SPEED: 1,
  Z_BEST_COMPRESSION: 9,
  Z_DEFAULT_COMPRESSION: -1,
  Z_FILTERED: 1,
  Z_HUFFMAN_ONLY: 2,
  Z_RLE: 3,
  Z_FIXED: 4,
  Z_DEFAULT_STRATEGY: 0,
  ZLIB_VERNUM: 4897,
  DEFLATE: 1,
  INFLATE: 2,
  GZIP: 3,
  GUNZIP: 4,
  DEFLATERAW: 5,
  INFLATERAW: 6,
  UNZIP: 7,
  BROTLI_DECODE: 8,
  BROTLI_ENCODE: 9,
  ZSTD_DECOMPRESS: 11,
  ZSTD_COMPRESS: 10,
  Z_MIN_WINDOWBITS: 8,
  Z_MAX_WINDOWBITS: 15,
  Z_DEFAULT_WINDOWBITS: 15,
  Z_MIN_CHUNK: 64,
  Z_MAX_CHUNK: Infinity,
  Z_DEFAULT_CHUNK: 16384,
  Z_MIN_MEMLEVEL: 1,
  Z_MAX_MEMLEVEL: 9,
  Z_DEFAULT_MEMLEVEL: 8,
  Z_MIN_LEVEL: -1,
  Z_MAX_LEVEL: 9,
  Z_DEFAULT_LEVEL: -1,
  BROTLI_OPERATION_PROCESS: 0,
  BROTLI_OPERATION_FLUSH: 1,
  BROTLI_OPERATION_FINISH: 2,
  BROTLI_OPERATION_EMIT_METADATA: 3,
  BROTLI_PARAM_MODE: 0,
  BROTLI_MODE_GENERIC: 0,
  BROTLI_MODE_TEXT: 1,
  BROTLI_MODE_FONT: 2,
  BROTLI_DEFAULT_MODE: 0,
  BROTLI_PARAM_QUALITY: 1,
  BROTLI_MIN_QUALITY: 0,
  BROTLI_MAX_QUALITY: 11,
  BROTLI_DEFAULT_QUALITY: 11,
  BROTLI_PARAM_LGWIN: 2,
  BROTLI_MIN_WINDOW_BITS: 10,
  BROTLI_MAX_WINDOW_BITS: 24,
  BROTLI_LARGE_MAX_WINDOW_BITS: 30,
  BROTLI_DEFAULT_WINDOW: 22,
  BROTLI_PARAM_LGBLOCK: 3,
  BROTLI_MIN_INPUT_BLOCK_BITS: 16,
  BROTLI_MAX_INPUT_BLOCK_BITS: 24,
  BROTLI_PARAM_DISABLE_LITERAL_CONTEXT_MODELING: 4,
  BROTLI_PARAM_SIZE_HINT: 5,
  BROTLI_PARAM_LARGE_WINDOW: 6,
  BROTLI_PARAM_NPOSTFIX: 7,
  BROTLI_PARAM_NDIRECT: 8,
  BROTLI_DECODER_RESULT_ERROR: 0,
  BROTLI_DECODER_RESULT_SUCCESS: 1,
  BROTLI_DECODER_RESULT_NEEDS_MORE_INPUT: 2,
  BROTLI_DECODER_RESULT_NEEDS_MORE_OUTPUT: 3,
  BROTLI_DECODER_PARAM_DISABLE_RING_BUFFER_REALLOCATION: 0,
  BROTLI_DECODER_PARAM_LARGE_WINDOW: 1,
  BROTLI_DECODER_NO_ERROR: 0,
  BROTLI_DECODER_SUCCESS: 1,
  BROTLI_DECODER_NEEDS_MORE_INPUT: 2,
  BROTLI_DECODER_NEEDS_MORE_OUTPUT: 3,
  BROTLI_DECODER_ERROR_FORMAT_EXUBERANT_NIBBLE: -1,
  BROTLI_DECODER_ERROR_FORMAT_RESERVED: -2,
  BROTLI_DECODER_ERROR_FORMAT_EXUBERANT_META_NIBBLE: -3,
  BROTLI_DECODER_ERROR_FORMAT_SIMPLE_HUFFMAN_ALPHABET: -4,
  BROTLI_DECODER_ERROR_FORMAT_SIMPLE_HUFFMAN_SAME: -5,
  BROTLI_DECODER_ERROR_FORMAT_CL_SPACE: -6,
  BROTLI_DECODER_ERROR_FORMAT_HUFFMAN_SPACE: -7,
  BROTLI_DECODER_ERROR_FORMAT_CONTEXT_MAP_REPEAT: -8,
  BROTLI_DECODER_ERROR_FORMAT_BLOCK_LENGTH_1: -9,
  BROTLI_DECODER_ERROR_FORMAT_BLOCK_LENGTH_2: -10,
  BROTLI_DECODER_ERROR_FORMAT_TRANSFORM: -11,
  BROTLI_DECODER_ERROR_FORMAT_DICTIONARY: -12,
  BROTLI_DECODER_ERROR_FORMAT_WINDOW_BITS: -13,
  BROTLI_DECODER_ERROR_FORMAT_PADDING_1: -14,
  BROTLI_DECODER_ERROR_FORMAT_PADDING_2: -15,
  BROTLI_DECODER_ERROR_FORMAT_DISTANCE: -16,
  BROTLI_DECODER_ERROR_FORMAT_BLOCK_SWITCH: -17,
  BROTLI_DECODER_ERROR_COMPOUND_DICTIONARY: -18,
  BROTLI_DECODER_ERROR_DICTIONARY_NOT_SET: -19,
  BROTLI_DECODER_ERROR_INVALID_ARGUMENTS: -20,
  BROTLI_DECODER_ERROR_ALLOC_CONTEXT_MODES: -21,
  BROTLI_DECODER_ERROR_ALLOC_TREE_GROUPS: -22,
  BROTLI_DECODER_ERROR_ALLOC_CONTEXT_MAP: -25,
  BROTLI_DECODER_ERROR_ALLOC_RING_BUFFER_1: -26,
  BROTLI_DECODER_ERROR_ALLOC_RING_BUFFER_2: -27,
  BROTLI_DECODER_ERROR_ALLOC_BLOCK_TYPE_TREES: -30,
  BROTLI_DECODER_ERROR_UNREACHABLE: -31,
  ZSTD_e_continue: 0,
  ZSTD_e_flush: 1,
  ZSTD_e_end: 2,
  ZSTD_fast: 1,
  ZSTD_dfast: 2,
  ZSTD_greedy: 3,
  ZSTD_lazy: 4,
  ZSTD_lazy2: 5,
  ZSTD_btlazy2: 6,
  ZSTD_btopt: 7,
  ZSTD_btultra: 8,
  ZSTD_btultra2: 9,
  ZSTD_c_compressionLevel: 100,
  ZSTD_c_windowLog: 101,
  ZSTD_c_hashLog: 102,
  ZSTD_c_chainLog: 103,
  ZSTD_c_searchLog: 104,
  ZSTD_c_minMatch: 105,
  ZSTD_c_targetLength: 106,
  ZSTD_c_strategy: 107,
  ZSTD_c_enableLongDistanceMatching: 160,
  ZSTD_c_ldmHashLog: 161,
  ZSTD_c_ldmMinMatch: 162,
  ZSTD_c_ldmBucketSizeLog: 163,
  ZSTD_c_ldmHashRateLog: 164,
  ZSTD_c_contentSizeFlag: 200,
  ZSTD_c_checksumFlag: 201,
  ZSTD_c_dictIDFlag: 202,
  ZSTD_c_nbWorkers: 400,
  ZSTD_c_jobSize: 401,
  ZSTD_c_overlapLog: 402,
  ZSTD_d_windowLogMax: 100,
  ZSTD_CLEVEL_DEFAULT: 3,
  ZSTD_error_no_error: 0,
  ZSTD_error_GENERIC: 1,
  ZSTD_error_prefix_unknown: 10,
  ZSTD_error_version_unsupported: 12,
  ZSTD_error_frameParameter_unsupported: 14,
  ZSTD_error_frameParameter_windowTooLarge: 16,
  ZSTD_error_corruption_detected: 20,
  ZSTD_error_checksum_wrong: 22,
  ZSTD_error_literals_headerWrong: 24,
  ZSTD_error_dictionary_corrupted: 30,
  ZSTD_error_dictionary_wrong: 32,
  ZSTD_error_dictionaryCreation_failed: 34,
  ZSTD_error_parameter_unsupported: 40,
  ZSTD_error_parameter_combination_unsupported: 41,
  ZSTD_error_parameter_outOfBound: 42,
  ZSTD_error_tableLog_tooLarge: 44,
  ZSTD_error_maxSymbolValue_tooLarge: 46,
  ZSTD_error_maxSymbolValue_tooSmall: 48,
  ZSTD_error_stabilityCondition_notRespected: 50,
  ZSTD_error_stage_wrong: 60,
  ZSTD_error_init_missing: 62,
  ZSTD_error_memory_allocation: 64,
  ZSTD_error_workSpace_tooSmall: 66,
  ZSTD_error_dstSize_tooSmall: 70,
  ZSTD_error_srcSize_wrong: 72,
  ZSTD_error_dstBuffer_null: 74,
  ZSTD_error_noForwardProgress_destFull: 80,
  ZSTD_error_noForwardProgress_inputEmpty: 82,
};

// The deprecated spellings of the zlib constants at the top of the module.
export const Z_NO_FLUSH = 0;
export const Z_PARTIAL_FLUSH = 1;
export const Z_SYNC_FLUSH = 2;
export const Z_FULL_FLUSH = 3;
export const Z_FINISH = 4;
export const Z_BLOCK = 5;
export const Z_OK = 0;
export const Z_STREAM_END = 1;
export const Z_NEED_DICT = 2;
export const Z_ERRNO = -1;
export const Z_STREAM_ERROR = -2;
export const Z_DATA_ERROR = -3;
export const Z_MEM_ERROR = -4;
export const Z_BUF_ERROR = -5;
export const Z_VERSION_ERROR = -6;
export const Z_NO_COMPRESSION = 0;
export const Z_BEST_SPEED = 1;
export const Z_BEST_COMPRESSION = 9;
export const Z_DEFAULT_COMPRESSION = -1;
export const Z_FILTERED = 1;
export const Z_HUFFMAN_ONLY = 2;
export const Z_RLE = 3;
export const Z_FIXED = 4;
export const Z_DEFAULT_STRATEGY = 0;
export const ZLIB_VERNUM = 4897;
export const Z_MIN_WINDOWBITS = 8;
export const Z_MAX_WINDOWBITS = 15;
export const Z_DEFAULT_WINDOWBITS = 15;
export const Z_MIN_CHUNK = 64;
export const Z_MAX_CHUNK = Infinity;
export const Z_DEFAULT_CHUNK = 16384;
export const Z_MIN_MEMLEVEL = 1;
export const Z_MAX_MEMLEVEL = 9;
export const Z_DEFAULT_MEMLEVEL = 8;
export const Z_MIN_LEVEL = -1;
export const Z_MAX_LEVEL = 9;
export const Z_DEFAULT_LEVEL = -1;

// Top-level zstd constants matching Node 26's `node:zlib` exports.
export const ZSTD_CLEVEL_DEFAULT = 3;
export const ZSTD_COMPRESS = 10;
export const ZSTD_DECOMPRESS = 11;
export const ZSTD_btlazy2 = 6;
export const ZSTD_btopt = 7;
export const ZSTD_btultra = 8;
export const ZSTD_btultra2 = 9;
export const ZSTD_c_chainLog = 103;
export const ZSTD_c_checksumFlag = 201;
export const ZSTD_c_compressionLevel = 100;
export const ZSTD_c_contentSizeFlag = 200;
export const ZSTD_c_dictIDFlag = 202;
export const ZSTD_c_enableLongDistanceMatching = 160;
export const ZSTD_c_hashLog = 102;
export const ZSTD_c_jobSize = 401;
export const ZSTD_c_ldmBucketSizeLog = 163;
export const ZSTD_c_ldmHashLog = 161;
export const ZSTD_c_ldmHashRateLog = 164;
export const ZSTD_c_ldmMinMatch = 162;
export const ZSTD_c_minMatch = 105;
export const ZSTD_c_nbWorkers = 400;
export const ZSTD_c_overlapLog = 402;
export const ZSTD_c_searchLog = 104;
export const ZSTD_c_strategy = 107;
export const ZSTD_c_targetLength = 106;
export const ZSTD_c_windowLog = 101;
export const ZSTD_d_windowLogMax = 100;
export const ZSTD_dfast = 2;
export const ZSTD_e_continue = 0;
export const ZSTD_e_end = 2;
export const ZSTD_e_flush = 1;
export const ZSTD_error_GENERIC = 1;
export const ZSTD_error_checksum_wrong = 22;
export const ZSTD_error_corruption_detected = 20;
export const ZSTD_error_dictionaryCreation_failed = 34;
export const ZSTD_error_dictionary_corrupted = 30;
export const ZSTD_error_dictionary_wrong = 32;
export const ZSTD_error_dstBuffer_null = 74;
export const ZSTD_error_dstSize_tooSmall = 70;
export const ZSTD_error_frameParameter_unsupported = 14;
export const ZSTD_error_frameParameter_windowTooLarge = 16;
export const ZSTD_error_init_missing = 62;
export const ZSTD_error_literals_headerWrong = 24;
export const ZSTD_error_maxSymbolValue_tooLarge = 46;
export const ZSTD_error_maxSymbolValue_tooSmall = 48;
export const ZSTD_error_memory_allocation = 64;
export const ZSTD_error_noForwardProgress_destFull = 80;
export const ZSTD_error_noForwardProgress_inputEmpty = 82;
export const ZSTD_error_no_error = 0;
export const ZSTD_error_parameter_combination_unsupported = 41;
export const ZSTD_error_parameter_outOfBound = 42;
export const ZSTD_error_parameter_unsupported = 40;
export const ZSTD_error_prefix_unknown = 10;
export const ZSTD_error_srcSize_wrong = 72;
export const ZSTD_error_stabilityCondition_notRespected = 50;
export const ZSTD_error_stage_wrong = 60;
export const ZSTD_error_tableLog_tooLarge = 44;
export const ZSTD_error_version_unsupported = 12;
export const ZSTD_error_workSpace_tooSmall = 66;
export const ZSTD_fast = 1;
export const ZSTD_greedy = 3;
export const ZSTD_lazy = 4;
export const ZSTD_lazy2 = 5;

export const codes = {
  Z_OK: 0,
  Z_STREAM_END: 1,
  Z_NEED_DICT: 2,
  Z_ERRNO: -1,
  Z_STREAM_ERROR: -2,
  Z_DATA_ERROR: -3,
  Z_MEM_ERROR: -4,
  Z_BUF_ERROR: -5,
  Z_VERSION_ERROR: -6,
  // node's `codes[codes[key]] = key` over the names, so each code reads back
  // to its name as well.
  "0": "Z_OK",
  "1": "Z_STREAM_END",
  "2": "Z_NEED_DICT",
  "-1": "Z_ERRNO",
  "-2": "Z_STREAM_ERROR",
  "-3": "Z_DATA_ERROR",
  "-4": "Z_MEM_ERROR",
  "-5": "Z_BUF_ERROR",
  "-6": "Z_VERSION_ERROR",
};

// ------------------------------------------------------------ validators

// node's `validateFiniteNumber`: false for the two values that mean the
// default, and a throw for anything else that is not a finite number.
function validateFiniteNumber(number: unknown, name: string): boolean {
  if (number === undefined) return false;
  if (typeof number === "number") {
    if (Number.isFinite(number)) return true;
    if (Number.isNaN(number)) return false;
    throw outOfRange(name, "a finite number", number);
  }
  throw invalidArgType(name, "number", number);
}

// node's `checkRangesOrGetDefault`.
function checkRangesOrGetDefault(number: unknown, name: string, lower: number, upper: number, def: number): number {
  if (!validateFiniteNumber(number, name)) return def;
  const n = number as number;
  if (n < lower || n > upper) throw outOfRange(name, `>= ${lower} and <= ${upper}`, n);
  return n;
}

function bufferTooLarge(max: number): NodeRangeError {
  return new NodeRangeError("ERR_BUFFER_TOO_LARGE", `Cannot create a Buffer larger than ${max} bytes`);
}

function trailingJunk(): NodeError {
  return new NodeError("ERR_TRAILING_JUNK_AFTER_STREAM_END", "Trailing junk found after the end of the compressed stream");
}

function isArrayBufferView(value: unknown): value is ArrayBufferView {
  return ArrayBuffer.isView(value);
}

// What a stream or a one-shot is given as bytes: a `Uint8Array` as it is, and
// any other view or buffer as a `Buffer` over the same memory.
function viewOf(value: ArrayBufferView | ArrayBuffer): Uint8Array {
  if (value instanceof Uint8Array) return value;
  if (value instanceof ArrayBuffer) return Buffer.from(value);
  return Buffer.from(value.buffer as ArrayBuffer, value.byteOffset, value.byteLength);
}

const FLUSH_BOUND_LOW = Z_NO_FLUSH_;
const FLUSH_BOUND_HIGH = Z_BLOCK_;

// What a stream of one mode is built with once every option has been held to
// its range, in the order node reads them: the engine's, then the stream's.
interface Settings {
  mode: number;
  windowBits: number;
  level: number;
  memLevel: number;
  strategy: number;
  dictionary: Uint8Array | undefined;
  chunkSize: number;
  flush: number;
  finishFlush: number;
  maxOutputLength: number;
  rejectGarbageAfterEnd: boolean;
}

function settings(opts: ZlibOptions | null | undefined, mode: number): Settings {
  let windowBits = Z_DEFAULT_WINDOWBITS_;
  let level = Z_DEFAULT_COMPRESSION_;
  let memLevel = Z_DEFAULT_MEMLEVEL_;
  let strategy = Z_DEFAULT_STRATEGY_;
  let dictionary: Uint8Array | undefined;
  let chunkSize = Z_DEFAULT_CHUNK_;
  let flush = Z_NO_FLUSH_;
  let finishFlush = Z_FINISH_;
  let maxOutputLength = kMaxLength;
  let rejectGarbageAfterEnd = false;
  if (opts) {
    // On the decompressing side a window of 0 asks the library to read it
    // from the stream's own header.
    if ((opts.windowBits == null || opts.windowBits === 0) && (mode === INFLATE || mode === GUNZIP || mode === UNZIP)) {
      windowBits = 0;
    } else {
      // `{ windowBits: 8 }` is a deflate window and not a gzip one.
      const min = Z_MIN_WINDOWBITS_ + (mode === GZIP ? 1 : 0);
      windowBits = checkRangesOrGetDefault(opts.windowBits, "options.windowBits", min, Z_MAX_WINDOWBITS_, Z_DEFAULT_WINDOWBITS_);
    }
    level = checkRangesOrGetDefault(opts.level, "options.level", Z_MIN_LEVEL_, Z_MAX_LEVEL_, Z_DEFAULT_COMPRESSION_);
    memLevel = checkRangesOrGetDefault(opts.memLevel, "options.memLevel", Z_MIN_MEMLEVEL_, Z_MAX_MEMLEVEL_, Z_DEFAULT_MEMLEVEL_);
    strategy = checkRangesOrGetDefault(opts.strategy, "options.strategy", Z_DEFAULT_STRATEGY_, Z_FIXED_, Z_DEFAULT_STRATEGY_);
    const dict = opts.dictionary;
    if (dict !== undefined) {
      if (!isArrayBufferView(dict) && !(dict instanceof ArrayBuffer)) {
        throw invalidArgType("options.dictionary", ["Buffer", "TypedArray", "DataView", "ArrayBuffer"], dict);
      }
      dictionary = viewOf(dict);
    }
    if (!validateFiniteNumber(opts.chunkSize, "options.chunkSize")) {
      chunkSize = Z_DEFAULT_CHUNK_;
    } else {
      chunkSize = opts.chunkSize as number;
      if (chunkSize < Z_MIN_CHUNK_) throw outOfRange("options.chunkSize", `>= ${Z_MIN_CHUNK_}`, chunkSize);
    }
    flush = checkRangesOrGetDefault(opts.flush, "options.flush", FLUSH_BOUND_LOW, FLUSH_BOUND_HIGH, Z_NO_FLUSH_);
    finishFlush = checkRangesOrGetDefault(opts.finishFlush, "options.finishFlush", FLUSH_BOUND_LOW, FLUSH_BOUND_HIGH, Z_FINISH_);
    maxOutputLength = checkRangesOrGetDefault(opts.maxOutputLength, "options.maxOutputLength", 1, kMaxLength, kMaxLength);
    if (opts.rejectGarbageAfterEnd !== undefined && typeof opts.rejectGarbageAfterEnd !== "boolean") {
      throw invalidArgType("options.rejectGarbageAfterEnd", "boolean", opts.rejectGarbageAfterEnd);
    }
    rejectGarbageAfterEnd = opts.rejectGarbageAfterEnd === true;
  }
  if (mode === DEFLATERAW && windowBits === 8) windowBits = 9;
  return { mode, windowBits, level, memLevel, strategy, dictionary, chunkSize, flush, finishFlush, maxOutputLength, rejectGarbageAfterEnd };
}

// ------------------------------------------------------------- the stream

// The flushes a write of nothing carries in from `flush()`, ordered by how
// much each forces out.
const kFlushFlagList = [Z_NO_FLUSH_, Z_BLOCK_, Z_PARTIAL_FLUSH_, Z_SYNC_FLUSH_, Z_FULL_FLUSH_, Z_FINISH_];
const flushiness = [0, 2, 3, 4, 5, 1];

function maxFlush(a: number, b: number): number {
  return flushiness[a]! > flushiness[b]! ? a : b;
}

// node marks six empty buffers with the flush each carries and recognises one
// when it reaches `_transform`; the same six, told apart by which one it is.
const kFlushBuffers: Buffer[] = [];
for (let i = 0; i < 6; i++) kFlushBuffers.push(Buffer.alloc(0));

function flushFlagOf(chunk: Buffer): number {
  if (chunk.byteLength !== 0) return -1;
  for (let i = 0; i < kFlushBuffers.length; i++) {
    if (chunk === kFlushBuffers[i]) return i;
  }
  return -1;
}

// What node's `genericNodeError` makes of a failure the library reported: a
// plain `Error` with zlib's status as `errno` and its name as `code`.
function engineError(handle: Handle): Error {
  return handle.error;
}

export class ZlibBase extends Transform<Buffer, Buffer> {
  bytesWritten = 0;
  _handle: Handle | null;
  _outBuffer: Buffer;
  _outOffset = 0;
  _chunkSize: number;
  _defaultFlushFlag: number;
  _finishFlushFlag: number;
  _defaultFullFlushFlag: number;
  _maxOutputLength: number;
  _rejectGarbageAfterEnd: boolean;
  #error: Error | null = null;

  // What node keeps on the handle for the write in flight: the chunk, its
  // callback, how much of each side it began with and how far through the
  // input it is.
  #buffer: Buffer | null = null;
  #cb: Callback | null = null;
  #availOutBefore = 0;
  #availInBefore = 0;
  #inOff = 0;
  #flushFlag = Z_NO_FLUSH_;
  #wrote = false;
  #writing: Handle | null = null;
  // A write that filled the output while the reader had no room, made again
  // at the reader's next `_read`: node's replaced `_read`.
  #again = false;
  // Made once, which is what node's handle holds its `processCallback` as.
  #afterWrite: () => void;

  constructor(opts: ZlibOptions | null | undefined, set: Settings, handle: Handle) {
    super(streamOptions(opts));
    this._handle = handle;
    this._outBuffer = Buffer.allocUnsafe(set.chunkSize);
    this._chunkSize = set.chunkSize;
    this._defaultFlushFlag = set.flush;
    this._finishFlushFlag = set.finishFlush;
    this._defaultFullFlushFlag = Z_FULL_FLUSH_;
    this._maxOutputLength = set.maxOutputLength;
    this._rejectGarbageAfterEnd = set.rejectGarbageAfterEnd;
    this.#afterWrite = () => this.#processCallback();
  }

  get _closed(): boolean {
    return !this._handle;
  }

  reset(): void {
    const handle = this._handle;
    if (!handle) throw new NodeError("ERR_ASSERTION", "zlib binding closed");
    if (!handle.reset()) this.#onError(handle);
  }

  override _flush(callback: TransformCallback): void {
    this._transform(Buffer.alloc(0), "buffer" as BufferEncoding, callback);
  }

  override _final(callback: Callback): void {
    callback();
  }

  flush(kind?: number | (() => void), callback?: () => void): void {
    let flushKind: unknown = kind;
    let cb = callback;
    if (typeof kind === "function" || (kind === undefined && !callback)) {
      cb = typeof kind === "function" ? kind : undefined;
      flushKind = this._defaultFullFlushFlag;
    }
    const k = checkRangesOrGetDefault(flushKind, "kind", FLUSH_BOUND_LOW, FLUSH_BOUND_HIGH, this._defaultFullFlushFlag);
    if (this.writableFinished) {
      if (cb) process.nextTick(cb);
    } else if (this.writableEnded) {
      if (cb) this.once("end", cb);
    } else {
      this.write(kFlushBuffers[kFlushFlagList.indexOf(k)]!, "buffer" as BufferEncoding, cb);
    }
  }

  close(callback?: Callback): void {
    if (callback) eos(this, callback);
    this.destroy();
  }

  override _destroy(err: Error | null, callback: (error?: Error | null) => void): void {
    closeEngine(this);
    callback(err);
  }

  override _transform(chunk: Buffer, _encoding: BufferEncoding, cb: TransformCallback): void {
    let flushFlag = this._defaultFlushFlag;
    const special = flushFlagOf(chunk);
    if (special >= 0) flushFlag = kFlushFlagList[special]!;
    // The last chunk also carries the finishing flush.
    if (this.writableEnded && this.writableLength === chunk.byteLength) {
      flushFlag = maxFlush(flushFlag, this._finishFlushFlag);
    }
    this.#processChunk(chunk, flushFlag, cb);
  }

  override _read(n: number): void {
    if (this.#again) {
      this.#again = false;
      this.#writeAgain();
    }
    super._read(n);
  }

  _processChunk(chunk: Buffer, flushFlag: number, cb?: Callback): Buffer | undefined {
    if (typeof cb === "function") {
      this.#processChunk(chunk, flushFlag, cb);
      return undefined;
    }
    return processChunkSync(this, chunk, flushFlag);
  }

  #processChunk(chunk: Buffer, flushFlag: number, cb: Callback): void {
    const handle = this._handle;
    if (!handle) {
      process.nextTick(cb);
      return;
    }
    this.#buffer = chunk;
    this.#cb = cb;
    this.#availOutBefore = this._chunkSize - this._outOffset;
    this.#availInBefore = chunk.byteLength;
    this.#inOff = 0;
    this.#flushFlag = flushFlag;
    this.#write(handle, chunk, 0, this.#availInBefore, this._outOffset, this.#availOutBefore);
  }

  #write(handle: Handle, chunk: Buffer, inOff: number, inLen: number, outOff: number, outLen: number): void {
    this.#writing = handle;
    this.#wrote = handle.write(this.#flushFlag, chunk, inOff, inLen, this._outBuffer, outOff, outLen);
    setImmediate(this.#afterWrite);
  }

  #writeAgain(): void {
    const handle = this._handle;
    if (!handle || this.#buffer === null) return;
    this.#write(handle, this.#buffer, this.#inOff, this.#availInBefore, this._outOffset, this._chunkSize);
  }

  #onError(handle: Handle): void {
    const error = engineError(handle);
    this.destroy(error);
    this.#error = error;
  }

  #finishChunk(err?: Error | null): void {
    const cb = this.#cb;
    this.#buffer = null;
    this.#cb = null;
    if (cb) cb(err);
  }

  // node's `processCallback`, a tick after the step it reads.
  #processCallback(): void {
    const handle = this.#writing!;
    this.#writing = null;
    if (!this.#wrote) {
      this.#onError(handle);
      return;
    }
    if (this.destroyed) {
      this.#finishChunk();
      return;
    }
    const availOutAfter = handle.availOutAfter;
    const availInAfter = handle.availInAfter;
    const inDelta = this.#availInBefore - availInAfter;
    this.bytesWritten += inDelta;
    const have = this.#availOutBefore - availOutAfter;
    let streamBufferIsFull = false;
    if (have > 0) {
      const out = this._outBuffer.subarray(this._outOffset, this._outOffset + have);
      this._outOffset += have;
      streamBufferIsFull = !this.push(out);
    }
    if (this.destroyed) {
      this.#finishChunk();
      return;
    }
    // The output buffer is used up, or the input is: a fresh one either way.
    if (availOutAfter === 0 || this._outOffset >= this._chunkSize) {
      this.#availOutBefore = this._chunkSize;
      this._outOffset = 0;
      this._outBuffer = Buffer.allocUnsafe(this._chunkSize);
    }
    if (availOutAfter === 0) {
      // Not done: the library has more for this chunk.
      this.#inOff += inDelta;
      this.#availInBefore = availInAfter;
      if (!streamBufferIsFull) this.#writeAgain();
      else this.#again = true;
      return;
    }
    if (availInAfter > 0) {
      // Room to spare and input left over: the stream ended before the
      // input did.
      if (this._rejectGarbageAfterEnd) {
        const err = trailingJunk();
        this.destroy(err);
        this.#finishChunk(err);
        return;
      }
      this.push(null);
    }
    this.#finishChunk();
  }
}

function closeEngine(engine: ZlibBase): void {
  engine._handle?.close();
  engine._handle = null;
}

// node's `processChunkSync`, for the shapes the whole-input call does not
// cover: a dictionary, a finishing flush of the program's own, the stream
// handed back with `info`, or bytes after the end refused.
function processChunkSync(self: ZlibBase, chunk: Uint8Array, flushFlag: number): Buffer {
  let availInBefore = chunk.byteLength;
  let availOutBefore = self._chunkSize - self._outOffset;
  let inOff = 0;
  let availOutAfter = 0;
  let availInAfter = 0;
  const buffers: Buffer[] = [];
  let nread = 0;
  let inputRead = 0;
  const handle = self._handle!;
  let buffer = self._outBuffer;
  let offset = self._outOffset;
  const chunkSize = self._chunkSize;
  for (;;) {
    if (!handle.write(flushFlag, chunk, inOff, availInBefore, buffer, offset, availOutBefore)) {
      const error = engineError(handle);
      self.destroy(error);
      throw error;
    }
    availOutAfter = handle.availOutAfter;
    availInAfter = handle.availInAfter;
    const inDelta = availInBefore - availInAfter;
    inputRead += inDelta;
    const have = availOutBefore - availOutAfter;
    if (have > 0) {
      const out = buffer.subarray(offset, offset + have);
      offset += have;
      buffers.push(out);
      nread += out.byteLength;
      if (nread > self._maxOutputLength) {
        closeEngine(self);
        throw bufferTooLarge(self._maxOutputLength);
      }
    }
    if (availOutAfter === 0 || offset >= chunkSize) {
      availOutBefore = chunkSize;
      offset = 0;
      buffer = Buffer.allocUnsafe(chunkSize);
    }
    if (availOutAfter === 0) {
      inOff += inDelta;
      availInBefore = availInAfter;
    } else {
      break;
    }
  }
  if (availInAfter > 0 && self._rejectGarbageAfterEnd) {
    closeEngine(self);
    throw trailingJunk();
  }
  self.bytesWritten = inputRead;
  closeEngine(self);
  if (nread === 0) return Buffer.alloc(0);
  return buffers.length === 1 ? buffers[0]! : Buffer.concat(buffers, nread);
}

export class Zlib extends ZlibBase {
  _level: number;
  _strategy: number;
  _mode: number;

  constructor(opts: ZlibOptions | null | undefined, mode: number) {
    const set = settings(opts, mode);
    const handle = binding.open(mode, set.windowBits, set.level, set.memLevel, set.strategy, set.dictionary ?? Buffer.alloc(0), set.rejectGarbageAfterEnd);
    super(opts, set, handle);
    this._level = set.level;
    this._strategy = set.strategy;
    this._mode = mode;
  }

  params(level: number, strategy: number, callback?: () => void): void {
    checkRangesOrGetDefault(level, "level", Z_MIN_LEVEL_, Z_MAX_LEVEL_, level);
    checkRangesOrGetDefault(strategy, "strategy", Z_DEFAULT_STRATEGY_, Z_FIXED_, strategy);
    if (this._level !== level || this._strategy !== strategy) {
      this.flush(Z_SYNC_FLUSH_, () => {
        const handle = this._handle;
        if (!handle) throw new NodeError("ERR_ASSERTION", "zlib binding closed");
        handle.params(level, strategy);
        if (!this.destroyed) {
          this._level = level;
          this._strategy = strategy;
          if (callback) callback();
        }
      });
    } else if (callback) {
      process.nextTick(callback);
    }
  }
}

export class Deflate extends Zlib {
  constructor(opts?: ZlibOptions) {
    super(opts, DEFLATE);
  }
}

export class Inflate extends Zlib {
  constructor(opts?: ZlibOptions) {
    super(opts, INFLATE);
  }
}

export class Gzip extends Zlib {
  constructor(opts?: ZlibOptions) {
    super(opts, GZIP);
  }
}

export class Gunzip extends Zlib {
  constructor(opts?: ZlibOptions) {
    super(opts, GUNZIP);
  }
}

export class DeflateRaw extends Zlib {
  constructor(opts?: ZlibOptions) {
    super(opts, DEFLATERAW);
  }
}

export class InflateRaw extends Zlib {
  constructor(opts?: ZlibOptions) {
    super(opts, INFLATERAW);
  }
}

export class Unzip extends Zlib {
  constructor(opts?: ZlibOptions) {
    super(opts, UNZIP);
  }
}

export function createDeflate(options?: ZlibOptions): Deflate {
  return new Deflate(options);
}

export function createInflate(options?: ZlibOptions): Inflate {
  return new Inflate(options);
}

export function createGzip(options?: ZlibOptions): Gzip {
  return new Gzip(options);
}

export function createGunzip(options?: ZlibOptions): Gunzip {
  return new Gunzip(options);
}

export function createDeflateRaw(options?: ZlibOptions): DeflateRaw {
  return new DeflateRaw(options);
}

export function createInflateRaw(options?: ZlibOptions): InflateRaw {
  return new InflateRaw(options);
}

export function createUnzip(options?: ZlibOptions): Unzip {
  return new Unzip(options);
}

// ------------------------------------------------------------ one shot

function make(mode: number, opts: ZlibOptions | undefined): Zlib {
  switch (mode) {
    case DEFLATE: return new Deflate(opts);
    case INFLATE: return new Inflate(opts);
    case GZIP: return new Gzip(opts);
    case GUNZIP: return new Gunzip(opts);
    case DEFLATERAW: return new DeflateRaw(opts);
    case INFLATERAW: return new InflateRaw(opts);
    default: return new Unzip(opts);
  }
}

// `info` answers the stream beside the bytes, which none of these names'
// types can say; it is refused rather than ignored.
function refuseInfo(opts: ZlibOptions | undefined): void {
  if (opts?.info === true) throw invalidArgType("options.info", "undefined", true);
}

// The marks a stream would have been built with, held to their ranges where
// the whole-input call builds none: node builds the stream either way.
function checkMarks(opts: ZlibOptions | undefined): void {
  if (!opts) return;
  const o = opts as StreamOptions;
  getHighWaterMark(false, o, "readableHighWaterMark", true);
  getHighWaterMark(false, o, "writableHighWaterMark", true);
}

// Whether the whole-input call answers this as node's stream would: it has
// no dictionary, finishes the way a stream does by default, and hands back
// only the bytes.
function whole(set: Settings): boolean {
  return set.dictionary === undefined && set.finishFlush === Z_FINISH_ && !set.rejectGarbageAfterEnd;
}

function maxText(set: Settings): string {
  return set.maxOutputLength === kMaxLength ? "" : String(set.maxOutputLength);
}

function syncInput(buffer: InputType): Uint8Array {
  if (typeof buffer === "string") return Buffer.from(buffer);
  if (!isArrayBufferView(buffer) && !(buffer instanceof ArrayBuffer)) {
    throw invalidArgType("buffer", ["string", "Buffer", "TypedArray", "DataView", "ArrayBuffer"], buffer);
  }
  return viewOf(buffer);
}

function zlibBufferSync(mode: number, buffer: InputType, opts: ZlibOptions | undefined): Buffer {
  const set = settings(opts, mode);
  checkMarks(opts);
  refuseInfo(opts);
  const input = syncInput(buffer);
  if (whole(set)) {
    return binding.wholeSync(input, mode, set.windowBits, set.level, set.memLevel, set.strategy, set.chunkSize, set.maxOutputLength, maxText(set));
  }
  const engine = make(mode, opts);
  return processChunkSync(engine, input, engine._finishFlushFlag);
}

// node's `zlibBuffer`: the stream fed the whole input, its output gathered.
function zlibBuffer(engine: ZlibBase, buffer: Uint8Array, callback: CompressCallback): void {
  const buffers: Buffer[] = [];
  let nread = 0;
  const onEnd = (): void => {
    const buf = nread === 0 ? Buffer.alloc(0) : buffers.length === 1 ? buffers[0]! : Buffer.concat(buffers, nread);
    engine.close();
    callback(null, buf);
  };
  engine.on("data", (chunk: Buffer) => {
    buffers.push(chunk);
    nread += chunk.length;
    if (nread > engine._maxOutputLength) {
      engine.close();
      engine.removeAllListeners("end");
      callback(bufferTooLarge(engine._maxOutputLength), Buffer.alloc(0));
    }
  });
  engine.on("error", (err: Error) => {
    engine.removeAllListeners("end");
    callback(err, Buffer.alloc(0));
  });
  engine.on("end", onEnd);
  engine.end(buffer);
}

function asyncInput(buffer: InputType): Uint8Array {
  if (typeof buffer === "string") return Buffer.from(buffer);
  if (isArrayBufferView(buffer) || buffer instanceof ArrayBuffer) return viewOf(buffer);
  throw invalidArgType("chunk", ["string", "Buffer", "TypedArray", "DataView"], buffer);
}

// The callback names, and with no callback this compiler's promise-answering
// shape of the same call, which is what `util.promisify` over node's makes.
function zlibAsync(mode: number, buffer: InputType, opts: ZlibOptions | undefined, callback: CompressCallback): void {
  const set = settings(opts, mode);
  checkMarks(opts);
  refuseInfo(opts);
  const input = asyncInput(buffer);
  if (whole(set)) {
    binding.whole(input, mode, set.windowBits, set.level, set.memLevel, set.strategy, set.chunkSize, set.maxOutputLength, maxText(set))
      .then((out) => callback(null, out), (err) => callback(err as Error, Buffer.alloc(0)));
    return;
  }
  zlibBuffer(make(mode, opts), input, callback);
}

function zlibPromise(mode: number, buffer: InputType, opts: ZlibOptions | undefined): Promise<Buffer> {
  return new Promise<Buffer>((resolve, reject) => {
    zlibAsync(mode, buffer, opts, (err, out) => {
      if (err) reject(err);
      else resolve(out);
    });
  });
}

function convenience(mode: number, buffer: InputType, opts?: ZlibOptions | CompressCallback, callback?: CompressCallback): Promise<Buffer> | undefined {
  if (typeof opts === "function") {
    zlibAsync(mode, buffer, {}, opts);
    return undefined;
  }
  if (typeof callback === "function") {
    zlibAsync(mode, buffer, opts, callback);
    return undefined;
  }
  return zlibPromise(mode, buffer, opts);
}

export function deflateSync(buffer: InputType, options?: ZlibOptions): Buffer {
  return zlibBufferSync(DEFLATE, buffer, options);
}

export function inflateSync(buffer: InputType, options?: ZlibOptions): Buffer {
  return zlibBufferSync(INFLATE, buffer, options);
}

export function gzipSync(buffer: InputType, options?: ZlibOptions): Buffer {
  return zlibBufferSync(GZIP, buffer, options);
}

export function gunzipSync(buffer: InputType, options?: ZlibOptions): Buffer {
  return zlibBufferSync(GUNZIP, buffer, options);
}

export function deflateRawSync(buffer: InputType, options?: ZlibOptions): Buffer {
  return zlibBufferSync(DEFLATERAW, buffer, options);
}

export function inflateRawSync(buffer: InputType, options?: ZlibOptions): Buffer {
  return zlibBufferSync(INFLATERAW, buffer, options);
}

export function unzipSync(buffer: InputType, options?: ZlibOptions): Buffer {
  return zlibBufferSync(UNZIP, buffer, options);
}

export function deflate(buffer: InputType, callback: CompressCallback): void;
export function deflate(buffer: InputType, options: ZlibOptions, callback: CompressCallback): void;
export function deflate(buffer: InputType, options?: ZlibOptions): Promise<Buffer>;
export function deflate(buffer: InputType, options?: ZlibOptions | CompressCallback, callback?: CompressCallback): Promise<Buffer> | undefined {
  return convenience(DEFLATE, buffer, options, callback);
}

export function inflate(buffer: InputType, callback: CompressCallback): void;
export function inflate(buffer: InputType, options: ZlibOptions, callback: CompressCallback): void;
export function inflate(buffer: InputType, options?: ZlibOptions): Promise<Buffer>;
export function inflate(buffer: InputType, options?: ZlibOptions | CompressCallback, callback?: CompressCallback): Promise<Buffer> | undefined {
  return convenience(INFLATE, buffer, options, callback);
}

export function gzip(buffer: InputType, callback: CompressCallback): void;
export function gzip(buffer: InputType, options: ZlibOptions, callback: CompressCallback): void;
export function gzip(buffer: InputType, options?: ZlibOptions): Promise<Buffer>;
export function gzip(buffer: InputType, options?: ZlibOptions | CompressCallback, callback?: CompressCallback): Promise<Buffer> | undefined {
  return convenience(GZIP, buffer, options, callback);
}

export function gunzip(buffer: InputType, callback: CompressCallback): void;
export function gunzip(buffer: InputType, options: ZlibOptions, callback: CompressCallback): void;
export function gunzip(buffer: InputType, options?: ZlibOptions): Promise<Buffer>;
export function gunzip(buffer: InputType, options?: ZlibOptions | CompressCallback, callback?: CompressCallback): Promise<Buffer> | undefined {
  return convenience(GUNZIP, buffer, options, callback);
}

export function deflateRaw(buffer: InputType, callback: CompressCallback): void;
export function deflateRaw(buffer: InputType, options: ZlibOptions, callback: CompressCallback): void;
export function deflateRaw(buffer: InputType, options?: ZlibOptions): Promise<Buffer>;
export function deflateRaw(buffer: InputType, options?: ZlibOptions | CompressCallback, callback?: CompressCallback): Promise<Buffer> | undefined {
  return convenience(DEFLATERAW, buffer, options, callback);
}

export function inflateRaw(buffer: InputType, callback: CompressCallback): void;
export function inflateRaw(buffer: InputType, options: ZlibOptions, callback: CompressCallback): void;
export function inflateRaw(buffer: InputType, options?: ZlibOptions): Promise<Buffer>;
export function inflateRaw(buffer: InputType, options?: ZlibOptions | CompressCallback, callback?: CompressCallback): Promise<Buffer> | undefined {
  return convenience(INFLATERAW, buffer, options, callback);
}

export function unzip(buffer: InputType, callback: CompressCallback): void;
export function unzip(buffer: InputType, options: ZlibOptions, callback: CompressCallback): void;
export function unzip(buffer: InputType, options?: ZlibOptions): Promise<Buffer>;
export function unzip(buffer: InputType, options?: ZlibOptions | CompressCallback, callback?: CompressCallback): Promise<Buffer> | undefined {
  return convenience(UNZIP, buffer, options, callback);
}

export function crc32(data: string | ArrayBufferView, value: number = 0): number {
  if (typeof data !== "string" && !isArrayBufferView(data)) {
    throw invalidArgType("data", ["Buffer", "TypedArray", "DataView", "string"], data);
  }
  if (typeof value !== "number") throw invalidArgType("value", "number", value);
  if (!Number.isInteger(value)) throw outOfRange("value", "an integer", value);
  if (value < 0 || value > 4294967295) throw outOfRange("value", ">= 0 and <= 4294967295", value);
  const bytes = typeof data === "string" ? Buffer.from(data) : viewOf(data);
  return binding.crc32(bytes, value + 0);
}

// ------------------------------------------------------------- CRC-32C (Castagnoli)

let crc32cTable: Uint32Array | null = null;

function getCrc32cTable(): Uint32Array {
  if (crc32cTable !== null) return crc32cTable;
  const tbl = new Uint32Array(256);
  for (let i = 0; i < 256; i++) {
    let c = i;
    for (let k = 0; k < 8; k++) {
      c = (c & 1) !== 0 ? (0x82f63b78 ^ (c >>> 1)) >>> 0 : (c >>> 1);
    }
    tbl[i] = c >>> 0;
  }
  crc32cTable = tbl;
  return tbl;
}

export function crc32c(data: string | ArrayBufferView, value: number = 0): number {
  if (typeof data !== "string" && !isArrayBufferView(data)) {
    throw invalidArgType("data", ["Buffer", "TypedArray", "DataView", "string"], data);
  }
  if (typeof value !== "number") throw invalidArgType("value", "number", value);
  if (!Number.isInteger(value)) throw outOfRange("value", "an integer", value);
  if (value < 0 || value > 4294967295) throw outOfRange("value", ">= 0 and <= 4294967295", value);
  const bytes = typeof data === "string" ? Buffer.from(data) : viewOf(data);
  const tbl = getCrc32cTable();
  let crc = (~value) >>> 0;
  for (let i = 0; i < bytes.length; i++) {
    crc = (tbl[(crc ^ bytes[i]!) & 0xff]! ^ (crc >>> 8)) >>> 0;
  }
  return (~crc) >>> 0;
}

// ------------------------------------------------------------- Node 27 ZIP Archive API

let maxZipContentSize = 268435456; // 256 MiB default in Node 27

export function getMaxZipContentSize(): number {
  return maxZipContentSize;
}

export function setMaxZipContentSize(size: number): void {
  if (typeof size !== "number" || !Number.isInteger(size) || size < 0) {
    throw outOfRange("size", "a non-negative integer", size);
  }
  maxZipContentSize = size;
}

export interface ZipEntryOptions {
  compress?: boolean;
  level?: number;
  comment?: string;
  modified?: Date;
  mode?: number;
}

export interface ZipArchiveOptions {
  comment?: string;
}

export interface ZipFileOptions {
  writable?: boolean;
  create?: boolean;
}

function toZipBytes(data: string | ArrayBuffer | ArrayBufferView | null | undefined): Buffer {
  if (data === null || data === undefined) return Buffer.alloc(0);
  if (typeof data === "string") return Buffer.from(data, "utf8");
  if (data instanceof Uint8Array) return Buffer.from(data);
  if (data instanceof ArrayBuffer) return Buffer.from(new Uint8Array(data));
  return Buffer.from(data.buffer as ArrayBuffer, data.byteOffset, data.byteLength);
}

function encodeDosTimeDate(date: Date): [number, number] {
  const year = Math.max(1980, Math.min(2107, date.getFullYear()));
  const dosDate = ((year - 1980) << 9) | ((date.getMonth() + 1) << 5) | date.getDate();
  const dosTime = (date.getHours() << 11) | (date.getMinutes() << 5) | (date.getSeconds() >> 1);
  return [dosTime & 0xffff, dosDate & 0xffff];
}

function decodeDosTimeDate(dosTime: number, dosDate: number): Date {
  const year = ((dosDate >> 9) & 0x7f) + 1980;
  const month = Math.max(1, (dosDate >> 5) & 0x0f) - 1;
  const day = Math.max(1, dosDate & 0x1f);
  const hour = (dosTime >> 11) & 0x1f;
  const minute = (dosTime >> 5) & 0x3f;
  const second = (dosTime & 0x1f) * 2;
  return new Date(year, month, day, hour, minute, second);
}

export class ZipEntry {
  readonly name: string;
  readonly nameBuffer: Buffer;
  readonly comment: string;
  readonly size: number;
  readonly compressedSize: number;
  readonly crc32: number;
  readonly method: number;
  readonly flags: number;
  readonly modified: Date;
  readonly mode: number;
  readonly isSymlink: boolean;
  readonly isDirectory: boolean;
  readonly isFile: boolean;
  private readonly _raw: Buffer;

  constructor(init: {
    name: string;
    nameBuffer?: Buffer;
    comment?: string;
    size: number;
    compressedSize: number;
    crc32: number;
    method: number;
    flags?: number;
    modified?: Date;
    mode?: number;
    isSymlink?: boolean;
    raw: Buffer;
  }) {
    this.name = init.name;
    this.nameBuffer = init.nameBuffer ?? Buffer.from(init.name, "utf8");
    this.comment = init.comment ?? "";
    this.size = init.size;
    this.compressedSize = init.compressedSize;
    this.crc32 = init.crc32;
    this.method = init.method;
    this.flags = init.flags ?? 0x0800; // UTF-8 filename flag
    this.modified = init.modified ?? new Date();
    this.isSymlink = init.isSymlink ?? false;
    this.isDirectory = !this.isSymlink && init.name.endsWith("/");
    this.isFile = !this.isSymlink && !this.isDirectory;
    this.mode = init.mode ?? (this.isDirectory ? 0o40755 : this.isSymlink ? 0o120777 : 0o100644);
    this._raw = init.raw;
  }

  get compressed(): boolean {
    return this.method !== 0;
  }

  rawContentSync(): Buffer {
    return Buffer.from(this._raw);
  }

  async rawContent(): Promise<Buffer> {
    return this.rawContentSync();
  }

  async *rawContentIterator(): AsyncGenerator<Buffer> {
    yield this.rawContentSync();
  }

  contentSync(): Buffer {
    if (this.size > maxZipContentSize) {
      throw new NodeRangeError("ERR_ZLIB_ZIP_MAX_CONTENT_SIZE", `ZIP entry '${this.name}' exceeds maximum content size of ${maxZipContentSize}`);
    }
    if (this.method === 0) return Buffer.from(this._raw);
    if (this.method === 8) return inflateRawSync(this._raw);
    throw new NodeError("ERR_ZLIB_ZIP_UNSUPPORTED_METHOD", `Unsupported ZIP compression method: ${this.method}`);
  }

  async content(): Promise<Buffer> {
    return this.contentSync();
  }

  async *contentIterator(): AsyncGenerator<Buffer> {
    yield this.contentSync();
  }

  static createSync(
    name: string,
    data?: string | ArrayBuffer | ArrayBufferView | null,
    options?: ZipEntryOptions,
  ): ZipEntry {
    const plain = toZipBytes(data);
    const checksum = crc32(plain);
    const wantCompress = options?.compress === true && plain.length > 0;
    let method = 0;
    let raw = plain;
    if (wantCompress) {
      const deflated = deflateRawSync(plain, options?.level !== undefined ? { level: options.level } : undefined);
      if (deflated.length < plain.length) {
        method = 8;
        raw = deflated;
      }
    }
    return new ZipEntry({
      name,
      comment: options?.comment ?? "",
      size: plain.length,
      compressedSize: raw.length,
      crc32: checksum,
      method,
      modified: options?.modified ?? new Date(),
      mode: options?.mode,
      raw,
    });
  }

  static async create(
    name: string,
    data?: string | ArrayBuffer | ArrayBufferView | null,
    options?: ZipEntryOptions,
  ): Promise<ZipEntry> {
    return ZipEntry.createSync(name, data, options);
  }

  static async createStream(
    name: string,
    source: AsyncIterable<Uint8Array | string>,
    options?: ZipEntryOptions,
  ): Promise<ZipEntry> {
    const parts: Buffer[] = [];
    for await (const chunk of source) {
      parts.push(typeof chunk === "string" ? Buffer.from(chunk, "utf8") : Buffer.from(chunk));
    }
    return ZipEntry.createSync(name, Buffer.concat(parts), options);
  }

  static createSymlink(name: string, target: string, options?: ZipEntryOptions): ZipEntry {
    const targetBuf = Buffer.from(target, "utf8");
    return new ZipEntry({
      name,
      comment: options?.comment ?? "",
      size: targetBuf.length,
      compressedSize: targetBuf.length,
      crc32: crc32(targetBuf),
      method: 0,
      modified: options?.modified ?? new Date(),
      mode: options?.mode ?? 0o120777,
      isSymlink: true,
      raw: targetBuf,
    });
  }

  static read(buffer: ArrayBuffer | ArrayBufferView): ZipEntry[] {
    return Array.from(new ZipBuffer(buffer).values());
  }
}

function buildZipChunks(entries: ZipEntry[], comment = ""): Buffer[] {
  const chunks: Buffer[] = [];
  const cdRecords: Buffer[] = [];
  let offset = 0;

  for (let i = 0; i < entries.length; i++) {
    const entry = entries[i]!;
    const nameBuf = entry.nameBuffer;
    const commentBuf = Buffer.from(entry.comment, "utf8");
    const raw = entry.rawContentSync();
    const [dosTime, dosDate] = encodeDosTimeDate(entry.modified);

    // Local file header (30 bytes + name)
    const lfh = Buffer.alloc(30 + nameBuf.length);
    lfh.writeUInt32LE(0x04034b50, 0);
    lfh.writeUInt16LE(20, 4); // version needed 2.0
    lfh.writeUInt16LE(entry.flags, 6);
    lfh.writeUInt16LE(entry.method, 8);
    lfh.writeUInt16LE(dosTime, 10);
    lfh.writeUInt16LE(dosDate, 12);
    lfh.writeUInt32LE(entry.crc32 >>> 0, 14);
    lfh.writeUInt32LE(entry.compressedSize >>> 0, 18);
    lfh.writeUInt32LE(entry.size >>> 0, 22);
    lfh.writeUInt16LE(nameBuf.length, 26);
    lfh.writeUInt16LE(0, 28); // extra len
    nameBuf.copy(lfh, 30);

    // Central directory header (46 bytes + name + comment)
    const cdh = Buffer.alloc(46 + nameBuf.length + commentBuf.length);
    cdh.writeUInt32LE(0x02014b50, 0);
    cdh.writeUInt16LE((3 << 8) | 20, 4); // UNIX + 2.0
    cdh.writeUInt16LE(20, 6);
    cdh.writeUInt16LE(entry.flags, 8);
    cdh.writeUInt16LE(entry.method, 10);
    cdh.writeUInt16LE(dosTime, 12);
    cdh.writeUInt16LE(dosDate, 14);
    cdh.writeUInt32LE(entry.crc32 >>> 0, 16);
    cdh.writeUInt32LE(entry.compressedSize >>> 0, 20);
    cdh.writeUInt32LE(entry.size >>> 0, 24);
    cdh.writeUInt16LE(nameBuf.length, 28);
    cdh.writeUInt16LE(0, 30); // extra len
    cdh.writeUInt16LE(commentBuf.length, 32);
    cdh.writeUInt16LE(0, 34); // disk number
    cdh.writeUInt16LE(0, 36); // internal attrs
    cdh.writeUInt32LE((entry.mode << 16) >>> 0, 38); // external attrs
    cdh.writeUInt32LE(offset >>> 0, 42);
    nameBuf.copy(cdh, 46);
    commentBuf.copy(cdh, 46 + nameBuf.length);

    chunks.push(lfh);
    if (raw.length > 0) chunks.push(raw);
    cdRecords.push(cdh);
    offset += lfh.length + raw.length;
  }

  const cdStart = offset;
  let cdSize = 0;
  for (let i = 0; i < cdRecords.length; i++) {
    chunks.push(cdRecords[i]!);
    cdSize += cdRecords[i]!.length;
  }

  const archiveComment = Buffer.from(comment, "utf8");
  const eocd = Buffer.alloc(22 + archiveComment.length);
  eocd.writeUInt32LE(0x06054b50, 0);
  eocd.writeUInt16LE(0, 4);
  eocd.writeUInt16LE(0, 6);
  eocd.writeUInt16LE(entries.length & 0xffff, 8);
  eocd.writeUInt16LE(entries.length & 0xffff, 10);
  eocd.writeUInt32LE(cdSize >>> 0, 12);
  eocd.writeUInt32LE(cdStart >>> 0, 16);
  eocd.writeUInt16LE(archiveComment.length, 20);
  archiveComment.copy(eocd, 22);
  chunks.push(eocd);
  return chunks;
}

function parseZipBuffer(buf: Buffer): { entries: Map<string, ZipEntry>; comment: string } {
  const entries = new Map<string, ZipEntry>();
  if (buf.length < 22) {
    throw new NodeError("ERR_ZLIB_ZIP_INVALID", "Invalid ZIP archive: buffer too small");
  }
  let eocdPos = -1;
  const minPos = Math.max(0, buf.length - 65557);
  for (let i = buf.length - 22; i >= minPos; i--) {
    if (buf.readUInt32LE(i) === 0x06054b50) {
      eocdPos = i;
      break;
    }
  }
  if (eocdPos === -1) {
    throw new NodeError("ERR_ZLIB_ZIP_INVALID", "Invalid ZIP archive: End of Central Directory not found");
  }
  const totalEntries = buf.readUInt16LE(eocdPos + 10);
  const cdOffset = buf.readUInt32LE(eocdPos + 16);
  const commentLen = buf.readUInt16LE(eocdPos + 20);
  const comment = commentLen > 0 ? buf.subarray(eocdPos + 22, eocdPos + 22 + commentLen).toString("utf8") : "";

  let pos = cdOffset;
  for (let i = 0; i < totalEntries && pos + 46 <= buf.length; i++) {
    if (buf.readUInt32LE(pos) !== 0x02014b50) break;
    const flags = buf.readUInt16LE(pos + 8);
    const method = buf.readUInt16LE(pos + 10);
    const dosTime = buf.readUInt16LE(pos + 12);
    const dosDate = buf.readUInt16LE(pos + 14);
    const entryCrc = buf.readUInt32LE(pos + 16);
    const compSize = buf.readUInt32LE(pos + 20);
    const uncompSize = buf.readUInt32LE(pos + 24);
    const nameLen = buf.readUInt16LE(pos + 28);
    const extraLen = buf.readUInt16LE(pos + 30);
    const cmtLen = buf.readUInt16LE(pos + 32);
    const extAttrs = buf.readUInt32LE(pos + 38);
    const localOffset = buf.readUInt32LE(pos + 42);
    const nameBuf = Buffer.from(buf.subarray(pos + 46, pos + 46 + nameLen));
    const name = nameBuf.toString("utf8");
    const entryComment = cmtLen > 0
      ? buf.subarray(pos + 46 + nameLen + extraLen, pos + 46 + nameLen + extraLen + cmtLen).toString("utf8")
      : "";
    pos += 46 + nameLen + extraLen + cmtLen;

    let raw = Buffer.alloc(0);
    if (localOffset + 30 <= buf.length && buf.readUInt32LE(localOffset) === 0x04034b50) {
      const lNameLen = buf.readUInt16LE(localOffset + 26);
      const lExtraLen = buf.readUInt16LE(localOffset + 28);
      const dataStart = localOffset + 30 + lNameLen + lExtraLen;
      raw = Buffer.from(buf.subarray(dataStart, dataStart + compSize));
    }
    const mode = (extAttrs >>> 16) & 0xffff;
    const isSymlink = (mode & 0o170000) === 0o120000;
    entries.set(
      name,
      new ZipEntry({
        name,
        nameBuffer: nameBuf,
        comment: entryComment,
        size: uncompSize,
        compressedSize: compSize,
        crc32: entryCrc,
        method,
        flags,
        modified: decodeDosTimeDate(dosTime, dosDate),
        mode: mode || undefined,
        isSymlink,
        raw,
      }),
    );
  }
  return { entries, comment };
}

export class ZipBuffer {
  readonly writable: boolean;
  comment: string;
  private readonly _entries: Map<string, ZipEntry>;

  constructor(buffer?: ArrayBuffer | ArrayBufferView, options?: { writable?: boolean; comment?: string }) {
    this.writable = options?.writable ?? (buffer === undefined);
    if (buffer !== undefined) {
      const parsed = parseZipBuffer(toZipBytes(buffer));
      this._entries = parsed.entries;
      this.comment = options?.comment ?? parsed.comment;
    } else {
      this._entries = new Map<string, ZipEntry>();
      this.comment = options?.comment ?? "";
    }
  }

  get size(): number {
    return this._entries.size;
  }

  has(name: string): boolean {
    return this._entries.has(name);
  }

  get(name: string): ZipEntry | undefined {
    return this._entries.get(name);
  }

  addEntry(entry: ZipEntry): this {
    this._entries.set(entry.name, entry);
    return this;
  }

  addSync(name: string, data?: string | ArrayBuffer | ArrayBufferView | null, options?: ZipEntryOptions): ZipEntry {
    const entry = ZipEntry.createSync(name, data, options);
    this._entries.set(name, entry);
    return entry;
  }

  async add(name: string, data?: string | ArrayBuffer | ArrayBufferView | null, options?: ZipEntryOptions): Promise<ZipEntry> {
    return this.addSync(name, data, options);
  }

  delete(name: string): boolean {
    return this._entries.delete(name);
  }

  clear(): void {
    this._entries.clear();
  }

  keys(): IterableIterator<string> {
    return this._entries.keys();
  }

  values(): IterableIterator<ZipEntry> {
    return this._entries.values();
  }

  entries(): IterableIterator<[string, ZipEntry]> {
    return this._entries.entries();
  }

  [Symbol.iterator](): IterableIterator<[string, ZipEntry]> {
    return this._entries.entries();
  }

  forEach(cb: (entry: ZipEntry, name: string, archive: ZipBuffer) => void): void {
    for (const [name, entry] of this._entries) {
      cb(entry, name, this);
    }
  }

  toBufferSync(): Buffer {
    return Buffer.concat(buildZipChunks(Array.from(this._entries.values()), this.comment));
  }

  async toBuffer(): Promise<Buffer> {
    return this.toBufferSync();
  }
}

export class ZipFile {
  readonly writable: boolean;
  private readonly _path: string;
  private readonly _buf: ZipBuffer;
  private _closed = false;

  private constructor(path: string, buf: ZipBuffer, writable: boolean) {
    this._path = path;
    this._buf = buf;
    this.writable = writable;
  }

  static openSync(path: string, options?: ZipFileOptions): ZipFile {
    const writable = options?.writable ?? false;
    let buf: ZipBuffer;
    if (fsBinding.existsSync(path)) {
      const data = fsBinding.readFileSync(path);
      buf = new ZipBuffer(data, { writable });
    } else if (writable || options?.create) {
      buf = new ZipBuffer(undefined, { writable: true });
    } else {
      const data = fsBinding.readFileSync(path);
      buf = new ZipBuffer(data, { writable });
    }
    return new ZipFile(path, buf, writable);
  }

  static async open(path: string, options?: ZipFileOptions): Promise<ZipFile> {
    return ZipFile.openSync(path, options);
  }

  get comment(): string {
    return this._buf.comment;
  }

  set comment(v: string) {
    this._buf.comment = v;
  }

  get size(): number {
    return this._buf.size;
  }

  has(name: string): boolean {
    return this._buf.has(name);
  }

  getSync(name: string): ZipEntry | undefined {
    return this._buf.get(name);
  }

  async get(name: string): Promise<ZipEntry | undefined> {
    return this._buf.get(name);
  }

  stream(name: string): AsyncGenerator<Buffer> {
    const entry = this._buf.get(name);
    if (!entry) {
      throw new NodeError("ERR_ZLIB_ZIP_ENTRY_NOT_FOUND", `ZIP entry '${name}' not found`);
    }
    return entry.contentIterator();
  }

  addEntrySync(entry: ZipEntry): this {
    this._buf.addEntry(entry);
    return this;
  }

  async addEntry(entry: ZipEntry): Promise<this> {
    return this.addEntrySync(entry);
  }

  addSync(name: string, data?: string | ArrayBuffer | ArrayBufferView | null, options?: ZipEntryOptions): ZipEntry {
    return this._buf.addSync(name, data, options);
  }

  async add(name: string, data?: string | ArrayBuffer | ArrayBufferView | null, options?: ZipEntryOptions): Promise<ZipEntry> {
    return this.addSync(name, data, options);
  }

  deleteSync(name: string): boolean {
    return this._buf.delete(name);
  }

  async delete(name: string): Promise<boolean> {
    return this.deleteSync(name);
  }

  compactSync(): void {
    if (this.writable) {
      fsBinding.writeFileSync(this._path, this._buf.toBufferSync());
    }
  }

  async compact(): Promise<void> {
    this.compactSync();
  }

  keys(): IterableIterator<string> {
    return this._buf.keys();
  }

  valuesSync(): IterableIterator<ZipEntry> {
    return this._buf.values();
  }

  async *values(): AsyncGenerator<ZipEntry> {
    for (const entry of this._buf.values()) yield entry;
  }

  entriesSync(): IterableIterator<[string, ZipEntry]> {
    return this._buf.entries();
  }

  async *entries(): AsyncGenerator<[string, ZipEntry]> {
    for (const pair of this._buf.entries()) yield pair;
  }

  [Symbol.iterator](): IterableIterator<[string, ZipEntry]> {
    return this._buf.entries();
  }

  forEachSync(cb: (entry: ZipEntry, name: string, archive: ZipFile) => void): void {
    for (const [name, entry] of this._buf.entries()) {
      cb(entry, name, this);
    }
  }

  async forEach(cb: (entry: ZipEntry, name: string, archive: ZipFile) => void | Promise<void>): Promise<void> {
    for (const [name, entry] of this._buf.entries()) {
      await cb(entry, name, this);
    }
  }

  closeSync(): void {
    if (this._closed) return;
    this._closed = true;
    if (this.writable) {
      fsBinding.writeFileSync(this._path, this._buf.toBufferSync());
    }
  }

  async close(): Promise<void> {
    this.closeSync();
  }

  [Symbol.dispose](): void {
    this.closeSync();
  }

  async [Symbol.asyncDispose](): Promise<void> {
    await this.close();
  }
}

export function* createZipArchiveSync(entries: Iterable<ZipEntry>, options?: ZipArchiveOptions): Generator<Buffer> {
  const list: ZipEntry[] = [];
  for (const e of entries) list.push(e);
  const chunks = buildZipChunks(list, options?.comment ?? "");
  for (let i = 0; i < chunks.length; i++) {
    yield chunks[i]!;
  }
}

export async function* createZipArchive(
  entries: Iterable<ZipEntry> | AsyncIterable<ZipEntry>,
  options?: ZipArchiveOptions,
): AsyncGenerator<Buffer> {
  const list: ZipEntry[] = [];
  if (typeof (entries as any)[Symbol.asyncIterator] === "function") {
    for await (const e of entries as AsyncIterable<ZipEntry>) list.push(e);
  } else {
    for (const e of entries as Iterable<ZipEntry>) list.push(e);
  }
  const chunks = buildZipChunks(list, options?.comment ?? "");
  for (let i = 0; i < chunks.length; i++) {
    yield chunks[i]!;
  }
}

export async function zipFiles(
  files: Record<string, string | ArrayBuffer | ArrayBufferView>,
  options?: ZipEntryOptions & ZipArchiveOptions,
): Promise<Buffer> {
  const entries: ZipEntry[] = [];
  const names = Object.keys(files);
  for (let i = 0; i < names.length; i++) {
    const name = names[i]!;
    entries.push(ZipEntry.createSync(name, files[name]!, options));
  }
  return Buffer.concat(buildZipChunks(entries, options?.comment ?? ""));
}
