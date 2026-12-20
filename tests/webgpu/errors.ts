import { gpu, GPUUncapturedErrorEvent, GPUValidationError } from "ferrits:webgpu";
const adapter = await gpu.requestAdapter();
if (adapter === null) throw new Error("no adapter");
const device = await adapter.requestDevice();
let seen: GPUUncapturedErrorEvent | null = null;
device.onuncapturederror = event => { seen = event; };
let listened = 0;
const listener = (): void => { listened++; };
device.addEventListener("uncapturederror", listener);
device.createShaderModule({ code: "totally not wgsl" });
await device.queue.onSubmittedWorkDone();
await new Promise<void>(resolve => { setTimeout(resolve, 20); });
const event = seen as GPUUncapturedErrorEvent | null;
if (event === null) throw new Error("an uncaptured error reaches its handler");
if (!(event.error instanceof GPUValidationError)) throw new Error("the error is typed");
if (event.type !== "uncapturederror") throw new Error("the event names itself");
if (listened !== 1) throw new Error("a listener is called beside the handler");
// Both go, and a later error is the runtime's to report rather than a
// handler's.
device.removeEventListener("uncapturederror", listener);
device.onuncapturederror = null;
// The event is constructible, which is what the standard says of it.
const made = new GPUUncapturedErrorEvent("uncapturederror", { error: new GPUValidationError("salama") });
if (made.type !== "uncapturederror" || made.error.message !== "salama")
  throw new Error("a constructed event carries its error");
device.destroy();
console.log("webgpu errors: ok", listened);
