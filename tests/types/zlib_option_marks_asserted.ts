// tsc-rejects: TS2353
// ferrits-refuses: Object literal may only specify known properties, and 'readableHighWaterMark' does not exist in type 'ZlibOptions'
//
// A zlib stream reads the three marks its `Transform` buffers to, and node's
// own typings declare none of them on `ZlibOptions`. So `tsc` refuses an
// object literal that writes one, and takes it under an assertion, which is
// how a program that sizes a stream writes it. This compiler reads the option
// either way and so has to say what `tsc` says about the first: a program it
// took and `tsc` did not would be the two disagreeing about what is valid.
import { createGunzip } from "node:zlib";

const sized = createGunzip({ chunkSize: 1024, readableHighWaterMark: 4096 } as object);
const plain = createGunzip({ chunkSize: 1024, readableHighWaterMark: 4096 });
console.log(sized.bytesWritten, plain.bytesWritten);
