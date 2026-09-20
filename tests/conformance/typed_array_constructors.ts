// tsc-diverges: TS2769 -- TypeScript rejects explicit or indexed undefined and
// mixed Number/BigInt inputs. These cases pin JavaScript's empty construction
// and runtime TypeError behavior, including zero-length typed arrays.
console.log("empty",
  new Int8Array().length, new Uint8Array().length,
  new Uint8ClampedArray().length, new Int16Array().length,
  new Uint16Array().length, new Int32Array().length,
  new Uint32Array().length, new Float16Array().length,
  new Float32Array().length, new Float64Array().length,
  new BigInt64Array().length, new BigUint64Array().length,
  new Float32Array(undefined).length);

const source = new Float64Array([-0, 0.1, -128.9, 255.5, 256.5, 65535.9,
  4294967295, NaN, Infinity, -Infinity]);
console.log("i8", new Int8Array(source).join(","));
console.log("u8", new Uint8Array(source).join(","));
console.log("clamped", new Uint8ClampedArray(source).join(","));
console.log("i16", new Int16Array(source).join(","));
console.log("u16", new Uint16Array(source).join(","));
console.log("i32", new Int32Array(source).join(","));
console.log("u32", new Uint32Array(source).join(","));
console.log("f16", new Float16Array(source).join(","));
console.log("f32", new Float32Array(source).join(","));
console.log("f64", new Float64Array(source).join(","));
console.log("zeros", Object.is(new Float16Array(source)[0], -0),
  Object.is(new Float32Array(source)[0], -0),
  Object.is(new Float64Array(source)[0], -0));
console.log("ties", new Uint8ClampedArray(new Float32Array([0.5, 1.5, 2.5, 3.5])).join(","));
console.log("from i8", new Float64Array(new Int8Array([-128, 127])).join(","));
console.log("from u8", new Float64Array(new Uint8Array([0, 255])).join(","));
console.log("from clamped", new Float64Array(new Uint8ClampedArray([0, 255])).join(","));
console.log("from i16", new Float64Array(new Int16Array([-32768, 32767])).join(","));
console.log("from u16", new Float64Array(new Uint16Array([0, 65535])).join(","));
console.log("from i32", new Float64Array(new Int32Array([-2147483648, 2147483647])).join(","));
console.log("from u32", new Float64Array(new Uint32Array([0, 4294967295])).join(","));
console.log("from f16", new Float64Array(new Float16Array([-0, 0.1, Infinity])).join(","));

const words = new Uint32Array([0x7fc12345, 0x80000000]);
const nan32 = new Float32Array(words.buffer);
const nan32Copy = new Float32Array(nan32);
console.log("nan32 bits", new Uint32Array(nan32Copy.buffer).join(","));
const bits64 = new BigUint64Array([0x7ff8123456789abcn, 0x8000000000000000n]);
const nan64Copy = new Float64Array(new Float64Array(bits64.buffer));
console.log("nan64 bits", new BigUint64Array(nan64Copy.buffer).join(","));

const bigUnsigned = new BigUint64Array([0n, 1n, (1n << 63n) - 1n, 1n << 63n, (1n << 64n) - 1n]);
const bigSigned = new BigInt64Array(bigUnsigned);
console.log("big signed", bigSigned.join(","));
console.log("big unsigned", new BigUint64Array(bigSigned).join(","));
const bigCopy = new BigInt64Array(bigSigned);
bigSigned[0] = 42n;
console.log("big independent", bigCopy[0]);

let evaluations = 0;
function getSource(): Float64Array {
  evaluations++;
  return source;
}
const copy = new Float32Array(getSource());
source[1] = 99;
copy[2] = 99;
console.log("independent", evaluations, copy[1], source[2]);
const window = new Uint16Array(new Uint16Array([10, 20, 30, 40]).buffer, 2, 2);
console.log("window", new Float64Array(window).join(","));
const shared = new SharedArrayBuffer(8);
const sharedSource = new Int32Array(shared);
sharedSource[0] = -123;
sharedSource[1] = 456;
const sharedCopy = new Float64Array(sharedSource);
sharedSource[0] = 99;
console.log("shared", sharedCopy.join(","));

try { new Float32Array(new BigInt64Array()); }
catch (e) { console.log("empty bigint to number", e instanceof TypeError); }
try { new BigInt64Array(new Uint8Array()); }
catch (e) { console.log("empty number to bigint", e instanceof TypeError); }
try { new BigUint64Array(new Float64Array([1])); }
catch (e) { console.log("number to bigint", e instanceof TypeError); }
try { new Uint8Array(new BigUint64Array([1n])); }
catch (e) { console.log("bigint to number", e instanceof TypeError); }

const detached = new ArrayBuffer(8);
const detachedView = new Float64Array(detached);
detached.transfer();
try { new Float64Array(detachedView); }
catch (e) { console.log("detached same", e instanceof TypeError); }
try { new Uint8Array(detachedView); }
catch (e) { console.log("detached different", e instanceof TypeError); }
const detachedEmpty = new ArrayBuffer(0);
const detachedEmptyView = new Uint8Array(detachedEmpty);
detachedEmpty.transfer();
try { new Uint8Array(detachedEmptyView); }
catch (e) { console.log("detached empty", e instanceof TypeError); }

const resizing = new ArrayBuffer(16, { maxByteLength: 32 });
const fixed = new Uint32Array(resizing, 0, 4);
const tracking = new Uint32Array(resizing, 8);
const emptyAtEnd = new Uint32Array(resizing, 4, 0);
resizing.resize(4);
try { new Float32Array(fixed); }
catch (e) { console.log("fixed out of bounds", e instanceof TypeError); }
try { new Uint32Array(tracking); }
catch (e) { console.log("tracking out of bounds", e instanceof TypeError); }
console.log("valid empty view", new Uint32Array(emptyAtEnd).length);

const lengths = [0, -0, NaN, 0.9, 1.9, -0.9];
for (let i = 0; i < lengths.length; i++) {
  console.log("length", new Float32Array(lengths[i]).length);
}
const invalidLengths = [-1, Infinity, -Infinity, 2 ** 53, 1e30];
for (let i = 0; i < invalidLengths.length; i++) {
  try { new Uint8Array(invalidLengths[i]); }
  catch (e) { console.log("invalid length", e instanceof RangeError); }
}
