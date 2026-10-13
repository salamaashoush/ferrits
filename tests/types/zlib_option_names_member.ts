// tsllvm-refuses: `inflateRawSync` here reads `level`, `chunkSize`, `maxOutputLength`, `highWaterMark`, `readableHighWaterMark`, `writableHighWaterMark`, and this object has a `windowBits`
//
// An option this build does not read is refused rather than taken and
// ignored, and the refusal names the member the program wrote. Twenty-one
// names share three rules, so the name has to come from the call: a rule that
// said `this` was naming nothing.
import { deflateRawSync, inflateRawSync } from "node:zlib";

const raw = deflateRawSync(new TextEncoder().encode("a window narrower than the default"));
console.log(inflateRawSync(raw, { windowBits: 9 }).length);
