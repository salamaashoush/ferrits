// The statics every typed array has, and the two ways to build one from
// values rather than from a length or a buffer.
//
// `from`, `of` and `new T([...])` are the same operation underneath: an array
// of numbers, converted the way a store at the receiving width converts. That
// is what makes `Int8Array.from([200])` answer -56 and
// `Uint8ClampedArray.from([300])` answer 255, which are two different
// conversions of the same input and the reason the width travels with the
// call rather than being read off the element size.

console.log(Int8Array.BYTES_PER_ELEMENT, Uint8Array.BYTES_PER_ELEMENT,
            Int16Array.BYTES_PER_ELEMENT, Int32Array.BYTES_PER_ELEMENT,
            Float32Array.BYTES_PER_ELEMENT, Float64Array.BYTES_PER_ELEMENT);

console.log(Int32Array.from([1, 2, 3]).join(","));
console.log(Int32Array.of(4, 5, 6).join(","));
console.log(new Int32Array([7, 8, 9]).join(","));

// The conversions, one per width, on the same values.
const values: number[] = [300, -5, 1.5, 70000];
console.log(Int8Array.from(values).join(","));
console.log(Uint8Array.from(values).join(","));
console.log(Uint8ClampedArray.from(values).join(","));
console.log(Int16Array.from(values).join(","));
console.log(Uint16Array.from(values).join(","));
console.log(Int32Array.from(values).join(","));
console.log(Uint32Array.from(values).join(","));
console.log(Float32Array.from(values).join(","));
console.log(Float64Array.from(values).join(","));

// `set` takes a view of any width and a plain array, converting either way.
const dst = new Int16Array(6);
dst.set([1, 2]);
dst.set(new Uint8Array([3, 4]), 2);
dst.set(new Int32Array([70000, -70000]), 4);
console.log(dst.join(","), dst.byteLength, dst.length);

const bytes = new Uint8Array(4);
bytes.set(new Float64Array([1.9, 255.5]), 1);
console.log(bytes.join(","));

// An empty one, and one built from a `Set`'s worth of values through an array.
console.log(Int32Array.from([]).length, Int32Array.of().length);
const seen = new Set<number>([3, 1, 2]);
console.log(Int32Array.from([...seen]).join(","));
