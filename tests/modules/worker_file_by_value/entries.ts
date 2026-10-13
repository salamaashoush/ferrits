// Where each worker starts, as a value the caller holds. Nothing here is a
// `new Worker`, so which file a thread runs is settled where one is made.
export const shout = (): URL => new URL("./shout.ts", import.meta.url);
export const whisper = (): URL => new URL("./whisper.ts", import.meta.url);
