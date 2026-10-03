// The global object read the ways a program that may run elsewhere reads it:
// a property it sets for itself through a cast, a builtin it may not have,
// and a library global through `globalThis`.
interface Tracer { label: string }
const tracer = (): Tracer | undefined => (globalThis as { __upmTrace?: Tracer }).__upmTrace;
console.log(tracer()?.label ?? "none");
(globalThis as { __upmTrace?: Tracer }).__upmTrace = { label: "set" };
console.log(tracer()?.label ?? "none");
const buffer = (globalThis as { Buffer?: typeof Buffer }).Buffer;
if (buffer) console.log(buffer.from("ab").toString("hex"));
console.log(Math.max(1, Math.min(globalThis.navigator?.hardwareConcurrency || 4, 64)) > 0);
const n = globalThis.navigator;
console.log(n.hardwareConcurrency > 0, typeof globalThis.navigator?.language);
