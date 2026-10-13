// tsllvm-refuses: `createGunzip` here reads `level`, and this object has a `chunkSize`: it sizes the chunks node's `Transform` hands on
//
// `chunkSize` and the three marks beside it size node's own `Transform`: how
// much one chunk of a zlib stream's output holds and how much is buffered
// either side of it. A zlib stream here is an object fed a chunk that answers
// what the chunk produced, so there is nothing for any of the four to size,
// and one taken and ignored would be a stream whose chunks are not the ones
// the program asked for. The refusal says which it is: the other names this
// build declines change the bytes, and these change none of them.
//
// The object is under an assertion because that is how a program whose
// options are built for more than one engine writes it, and the options are
// read through one.
import { createGunzip } from "node:zlib";

const gunzip = createGunzip({ chunkSize: 1024, readableHighWaterMark: 4096 } as object);
console.log(gunzip.bytesWritten);
