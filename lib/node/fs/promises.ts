// `node:fs/promises`: its table under `tsllvm:internal/fs/promises`, with the
// streams a `FileHandle` makes, which are `fs`'s own classes.

import "../internal/fs/streams.ts";

export * from "tsllvm:internal/fs/promises";
