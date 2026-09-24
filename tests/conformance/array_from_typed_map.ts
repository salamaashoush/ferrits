// `Array.from(typed, f)` copies the typed array into an array of numbers for
// `f` to read, whatever `f` answers. An integer width copies exactly into
// either payload and was refused anyway when the program's arrays hold
// integers; a float width needs the payload of doubles, which the
// representation pass now asks for.

const bytes = new Uint8Array([1, 15, 255]);
console.log(Array.from(bytes, (b) => b.toString(16).padStart(2, "0")).join(""));
console.log(Array.from(new Int16Array([-3, 7]), (x, i) => x * 2 + i));
console.log(Array.from(new Float32Array([1.5, 2.25]), (x) => String(x)));
console.log(Array.from(new Float64Array([0.1, -0.5]), (x) => x * 10));
const counts: number[] = [1, 2, 3];
counts.push(4);
console.log(counts, Array.from(new Uint16Array([65, 66]), (c) => String.fromCharCode(c)).join(""));
