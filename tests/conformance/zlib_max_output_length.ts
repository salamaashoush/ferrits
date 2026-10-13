// `maxOutputLength`, and what a failed transform is told apart by.
//
// A program that inflates what it was sent bounds the answer, because a few
// kilobytes can claim to be gigabytes, and then reads the error's `code` to
// say which of two things happened: `ERR_BUFFER_TOO_LARGE` for an answer past
// the bound, a `Z_` name for a stream zlib refused. Both are node's, and so
// is which one a stream that is too long and broken gets.
//
// Nothing here depends on the compressed bytes, which are zlib-ng's on one
// side and zlib's on the other: every stream is damaged in its header or its
// trailer, which the format fixes, or not at all.
import {
  gzipSync, gunzipSync, deflateSync, inflateSync, deflateRawSync, inflateRawSync,
  unzipSync,
} from "node:zlib";

const enc = new TextEncoder();
const dec = new TextDecoder();

function attempt(label: string, run: () => Uint8Array): void {
  try {
    console.log(label, "ok", run().length);
  } catch (error) {
    const e = error as { name?: string; message?: string; code?: string; errno?: number };
    const kind = error instanceof RangeError ? "RangeError" : error instanceof Error ? "Error" : "other";
    console.log(label, kind, e.name, e.code, e.errno, JSON.stringify(e.message));
  }
}

function join(parts: Uint8Array[]): Uint8Array {
  let n = 0;
  for (const p of parts) n += p.length;
  const out = new Uint8Array(n);
  let at = 0;
  for (const p of parts) {
    out.set(p, at);
    at += p.length;
  }
  return out;
}

let text = "";
for (let i = 0; i < 20; i++) text += "abcdefgh";
const small = enc.encode(text);
const gz = gzipSync(small);
const df = deflateSync(small);
const raw = deflateRawSync(small);

// The bound is on the answer, and an answer of exactly that many bytes fits.
attempt("gunzip under", () => gunzipSync(gz, { maxOutputLength: 4096 }));
attempt("gunzip exact", () => gunzipSync(gz, { maxOutputLength: small.length }));
attempt("gunzip over", () => gunzipSync(gz, { maxOutputLength: small.length - 1 }));
attempt("inflate exact", () => inflateSync(df, { maxOutputLength: small.length }));
attempt("inflate over", () => inflateSync(df, { maxOutputLength: 10 }));
attempt("inflateRaw exact", () => inflateRawSync(raw, { maxOutputLength: small.length }));
attempt("inflateRaw over", () => inflateRawSync(raw, { maxOutputLength: 10 }));
attempt("unzip gzip over", () => unzipSync(gz, { maxOutputLength: 10 }));
attempt("unzip zlib over", () => unzipSync(df, { maxOutputLength: 10 }));
attempt("unzip exact", () => unzipSync(gz, { maxOutputLength: small.length }));

// It bounds a deflater's answer too, which nobody needs and node does.
attempt("gzip over", () => gzipSync(small, { maxOutputLength: 5 }));
attempt("deflate over", () => deflateSync(small, { maxOutputLength: 5 }));
attempt("deflateRaw over", () => deflateRawSync(small, { maxOutputLength: 5 }));
attempt("gzip under", () => gunzipSync(gzipSync(small, { maxOutputLength: 4096 })));

// The default is the longest a `Buffer` may be, which `undefined` and a NaN
// both ask for; a fraction is a bound like any other and is printed as one.
const unset: number | undefined = undefined;
attempt("max undefined", () => gunzipSync(gz, { maxOutputLength: unset }));
attempt("max NaN", () => gunzipSync(gz, { maxOutputLength: NaN }));
attempt("max longest", () => gunzipSync(gz, { maxOutputLength: 9007199254740991 }));
attempt("max fraction", () => gunzipSync(gz, { maxOutputLength: 1.5 }));
attempt("max with level", () => gunzipSync(gz, { level: 9, maxOutputLength: 10 }));

// Outside the range is an argument error, thrown before anything is read.
attempt("max zero", () => gunzipSync(gz, { maxOutputLength: 0 }));
attempt("max negative zero", () => gunzipSync(gz, { maxOutputLength: -0 }));
attempt("max negative", () => gunzipSync(gz, { maxOutputLength: -1 }));
attempt("max past longest", () => gunzipSync(gz, { maxOutputLength: 9007199254740992 }));
attempt("max huge", () => gunzipSync(gz, { maxOutputLength: 1e21 }));
attempt("max infinite", () => gunzipSync(gz, { maxOutputLength: Infinity }));
attempt("max minus infinite", () => gunzipSync(gz, { maxOutputLength: -Infinity }));
attempt("max on bad data", () => gunzipSync(enc.encode("not gzip"), { maxOutputLength: 0 }));

// `level` goes through the same rule, on an inflater as well.
attempt("level ten", () => gzipSync(small, { level: 10 }));
attempt("level too low", () => gzipSync(small, { level: -2 }));
attempt("level infinite", () => gzipSync(small, { level: Infinity }));
attempt("level on inflate", () => gunzipSync(gz, { level: 10 }));
attempt("level before max", () => gunzipSync(gz, { level: 10, maxOutputLength: 0 }));
attempt("level NaN", () => gunzipSync(gzipSync(small, { level: NaN })));
attempt("level fraction", () => gunzipSync(gzipSync(small, { level: 1.5 })));
attempt("level default", () => gunzipSync(gzipSync(small, { level: -1 })));
attempt("level none", () => gunzipSync(gzipSync(small, { level: 0 })));

// What zlib refuses, by its own name and number.
const junk = enc.encode("not a gzip stream at all");
attempt("gunzip junk", () => gunzipSync(junk));
attempt("inflate junk", () => inflateSync(junk));
attempt("inflateRaw junk", () => inflateRawSync(junk));
attempt("unzip junk", () => unzipSync(junk));
attempt("gunzip nothing", () => gunzipSync(new Uint8Array(0)));
attempt("inflate nothing", () => inflateSync(new Uint8Array(0)));
attempt("inflateRaw nothing", () => inflateRawSync(new Uint8Array(0)));
attempt("unzip nothing", () => unzipSync(new Uint8Array(0)));
attempt("unzip one byte", () => unzipSync(gz.subarray(0, 1)));
attempt("gunzip header only", () => gunzipSync(gz.subarray(0, 10)));
attempt("gunzip cut trailer", () => gunzipSync(gz.subarray(0, gz.length - 6)));
attempt("inflate cut trailer", () => inflateSync(df.subarray(0, df.length - 2)));

// The trailer is the checksum and then the length, four bytes each. Each
// stream is damaged in a copy: a `Buffer`'s `slice` is a view of the same
// bytes, and the stream is read again below.
function damaged(stream: Uint8Array, fromEnd: number): Uint8Array {
  const out = new Uint8Array(stream);
  const at = out.length - fromEnd;
  out[at] = (out[at] ?? 0) ^ 0xff;
  return out;
}
attempt("gunzip checksum", () => gunzipSync(damaged(gz, 8)));
attempt("gunzip length", () => gunzipSync(damaged(gz, 1)));
attempt("inflate checksum", () => inflateSync(damaged(df, 1)));
attempt("gunzip method", () => gunzipSync(damaged(gz, gz.length - 2)));

// A gzip stream is every member it holds, one after another; zeroes after
// the last are padding, and anything else is a member that does not start
// like one. The other two framings end where they end.
const second = gzipSync(enc.encode("-second"));
const both = gunzipSync(join([gz, second]));
console.log("two members", both.length, dec.decode(both) === text + "-second");
attempt("unzip two members", () => unzipSync(join([gz, second])));
attempt("members bounded", () => gunzipSync(join([gz, second]), { maxOutputLength: small.length }));
attempt("zero padding", () => gunzipSync(join([gz, new Uint8Array(7)])));
attempt("trailing junk", () => gunzipSync(join([gz, junk])));
attempt("member then junk", () => gunzipSync(join([gz, second, junk])));
attempt("inflate trailing junk", () => inflateSync(join([df, junk])));
attempt("inflateRaw trailing junk", () => inflateRawSync(join([raw, junk])));

// A stream that is both too long and broken. The answer is checked against
// the bound sixteen kilobytes at a time and the stream's own failure comes
// first within a step, so which one it is depends on where the bound falls:
// this stream is 40000 bytes, and its fault is not reached until the last of
// them is out.
let long = "";
for (let i = 0; i < 4000; i++) long += "0123456789";
const big = gzipSync(enc.encode(long));
const bigBad = damaged(big, 8);
const bigCut = big.subarray(0, big.length - 6);
for (const max of [100, 16383, 16384, 32767, 32768, 39999, 40000]) {
  attempt(`whole at ${max}`, () => gunzipSync(big, { maxOutputLength: max }));
  attempt(`broken at ${max}`, () => gunzipSync(bigBad, { maxOutputLength: max }));
  attempt(`cut at ${max}`, () => gunzipSync(bigCut, { maxOutputLength: max }));
}

// A stream whose trailer claims four gigabytes is still twenty bytes, and is
// read as far as its lie.
const liar = new Uint8Array(gzipSync(enc.encode("x")));
for (let i = 1; i <= 4; i++) liar[liar.length - i] = 0xff;
attempt("lying length", () => gunzipSync(liar));
attempt("lying length bounded", () => gunzipSync(liar, { maxOutputLength: 1 }));
