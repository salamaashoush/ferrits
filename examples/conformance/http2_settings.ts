// The eight settings read one at a time, which is the half
// `examples/extensions/http2.ts` does not do: it prints the object, and this
// reads every field out of it. A wrong offset in the interned shape shows here
// and nowhere else, the enumeration order being right either way.
//
// tsc-diverges: TS2551 -- node's own `Settings` type has no `maxHeaderSize`,
// though `getDefaultSettings()` reports one at run time. Reading it is what
// this file is for, so the code is declared rather than the read dropped.
//
// Eight fields, six numbers and two booleans, so the object is interned at the
// call rather than being a record: a record's fields are every one eight bytes
// so the runtime can lay one out without knowing the shape, and a boolean is
// one byte.
import { getDefaultSettings } from "node:http2";

const d = getDefaultSettings();
console.log(d.headerTableSize, d.enablePush, d.initialWindowSize, d.maxFrameSize);
console.log(d.maxConcurrentStreams, d.maxHeaderSize, d.maxHeaderListSize, d.enableConnectProtocol);
