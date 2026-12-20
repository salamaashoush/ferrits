import { gpu, GPUBufferUsage, GPUMapMode, GPUValidationError } from "ferrits:webgpu";

function check(value: boolean, message: string): void {
  if (!value) throw new Error(message);
}

async function main(): Promise<void> {
  const adapter = await gpu.requestAdapter();
  if (adapter === null) throw new Error("WebGPU adapter required");
  const device = await adapter.requestDevice({ label: "Salama GPU", defaultQueue: { label: "transfer queue" } });
  check(device.label === "Salama GPU" && device.queue.label === "transfer queue", "descriptor labels");
  const source = device.createBuffer({ size: 64, usage: GPUBufferUsage.COPY_SRC | GPUBufferUsage.COPY_DST });
  const result = device.createBuffer({ size: 64, usage: GPUBufferUsage.COPY_DST | GPUBufferUsage.MAP_READ });
  const words = new Uint32Array(20);
  for (let i = 0; i < words.length; i++) words[i] = (i + 1) * 1234567;
  device.queue.writeBuffer(source, 0, words.subarray(1, 19), 1, 16);
  const encoder = device.createCommandEncoder({ label: "copy" });
  encoder.copyBufferToBuffer(source, 0, result, 0, 64);
  device.queue.submit([encoder.finish()]);
  check(result.mapState === "unmapped", "initial map state");
  const pending = result.mapAsync(GPUMapMode.READ);
  check(result.mapState === "pending", "pending map state");
  await pending;
  check(result.mapState === "mapped", "mapped state");
  const range = result.getMappedRange();
  const actual = new Uint32Array(range);
  for (let i = 0; i < actual.length; i++) check(actual[i] === words[i + 2], "copied word");
  check(actual.length === 16, "readback length");
  let overlap = false;
  try { result.getMappedRange(8, 8); } catch (error) {
    overlap = error instanceof Error && error.name === "OperationError";
  }
  check(overlap, "overlapping mapping rejected");
  let transferred = false;
  try { range.transfer(); } catch (error) { transferred = error instanceof TypeError; }
  check(transferred && range.byteLength === 64, "mapped buffer transfer protected");
  const ordinary = new ArrayBuffer(8);
  let cloned = false;
  try { structuredClone([ordinary, range], { transfer: [ordinary, range] }); } catch (error) {
    cloned = error instanceof Error && error.name === "DataCloneError";
  }
  check(cloned && ordinary.byteLength === 8 && range.byteLength === 64, "transfer list prevalidated");
  result.unmap();
  check(range.byteLength === 0 && actual.length === 0 && result.mapState === "unmapped", "unmap detaches views");
  await device.queue.onSubmittedWorkDone();
  device.pushErrorScope("validation");
  device.createBuffer({ size: 16, usage: GPUBufferUsage.MAP_READ | GPUBufferUsage.UNIFORM });
  const error = await device.popErrorScope();
  check(error instanceof GPUValidationError && error.message.length > 0, "typed validation scope");
  device.pushErrorScope("validation");
  check(await device.popErrorScope() === null, "empty scope");
  const mapped = device.createBuffer({ size: 16, usage: GPUBufferUsage.COPY_SRC, mappedAtCreation: true });
  const retained = new Uint32Array(mapped.getMappedRange());
  retained[0] = 42;
  device.destroy();
  check(retained.length === 0, "device destruction detaches mappings");
  source.destroy();
  result.destroy();
  mapped.destroy();
  console.log("webgpu buffers: ok");
}

await main();
