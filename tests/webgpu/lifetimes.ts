import { gpu, GPUBufferUsage, GPUMapMode, GPUValidationError } from "ferrits:webgpu";

function check(value: boolean, message: string): void {
  if (!value) throw new Error(message);
}

async function observesAbort(pending: Promise<void>): Promise<boolean> {
  try { await pending; } catch (error) {
    return error instanceof DOMException && error.name === "AbortError";
  }
  return false;
}

async function main(): Promise<void> {
  const adapter = await gpu.requestAdapter();
  if (adapter === null) throw new Error("WebGPU adapter required");
  const device = await adapter.requestDevice();
  const source = device.createBuffer({ size: 32, usage: GPUBufferUsage.COPY_SRC, mappedAtCreation: true });
  new Uint32Array(source.getMappedRange(0, 16)).fill(321);
  let reserved = false;
  try { source.getMappedRange(8, 8); } catch (error) {
    reserved = error instanceof DOMException && error.name === "OperationError";
  }
  check(reserved, "dropped view keeps mapping reservation");
  const tail = new Uint32Array(source.getMappedRange(16, 16));
  tail.fill(789);
  source.unmap();
  check(tail.length === 0, "write mapping detached");
  const target = device.createBuffer({ size: 32, usage: GPUBufferUsage.COPY_DST | GPUBufferUsage.MAP_READ });
  const encoder = device.createCommandEncoder();
  encoder.copyBufferToBuffer(source, 0, target, 0, 32);
  device.queue.submit([encoder.finish()]);
  const aborted = observesAbort(target.mapAsync(GPUMapMode.READ));
  target.unmap();
  const current = target.mapAsync(GPUMapMode.READ);
  check(await aborted, "unmap rejects pending mapping");
  await current;
  const view = new Uint32Array(target.getMappedRange());
  for (let i = 0; i < 8; i++) check(view[i] === (i < 4 ? 321 : 789), "mapped writes reached GPU");
  target.destroy();
  check(view.length === 0 && target.mapState === "unmapped", "destroy detaches mappings");
  device.pushErrorScope("validation");
  let invalidMap = false;
  try { await target.mapAsync(GPUMapMode.READ); } catch (error) {
    invalidMap = error instanceof DOMException && error.name === "OperationError";
  }
  check(invalidMap, "destroyed buffer refuses mapping");
  check(await device.popErrorScope() instanceof GPUValidationError, "destroyed mapping reports validation");
  let conversion = false;
  try { await target.mapAsync(-1); } catch (error) { conversion = error instanceof TypeError; }
  check(conversion, "mapAsync WebIDL conversion rejects");
  let emptyScope = false;
  try { await device.popErrorScope(); } catch (error) {
    emptyScope = error instanceof DOMException && error.name === "OperationError";
  }
  check(emptyScope, "empty scope stack rejects");
  await device.queue.onSubmittedWorkDone();
  source.destroy();
  device.destroy();
  console.log("webgpu lifetimes: ok");
}

await main();
