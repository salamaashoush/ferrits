import { gpu, GPUBufferUsage, type GPUFeatureName } from "ferrits:webgpu";

function check(value: boolean, message: string): void {
  if (!value) throw new Error(message);
}

async function main(): Promise<void> {
  check(await gpu.requestAdapter({ featureLevel: "" }) === null, "unknown feature level returns null");
  const adapter = await gpu.requestAdapter();
  if (adapter === null) throw new Error("WebGPU adapter required");
  let invalidFeature = false;
  try { await adapter.requestDevice({ requiredFeatures: ["invalid-feature" as GPUFeatureName] }); } catch (error) {
    invalidFeature = error instanceof TypeError;
  }
  check(invalidFeature, "feature enum validated");
  let invalidLimit = false;
  try { await adapter.requestDevice({ requiredLimits: { invalidLimit: 1 } }); } catch (error) {
    invalidLimit = error instanceof DOMException && error.name === "OperationError";
  }
  check(invalidLimit, "unknown required limit rejected");
  const device = await adapter.requestDevice({ label: "Salama\0\ud800", requiredLimits: { ignored: undefined }, defaultQueue: { label: "queue\0\ud800" } });
  check(device.label === "Salama\0\ufffd" && device.queue.label === "queue\0\ufffd", "USV labels preserve NUL and replace isolated surrogate");
  const buffer = device.createBuffer({ size: 32, usage: GPUBufferUsage.COPY_DST });
  const data = new Uint32Array(4);
  data.buffer.transfer();
  let detached = false;
  try { device.queue.writeBuffer(buffer, 0, data, 1, 4); } catch (error) { detached = error instanceof TypeError; }
  check(detached, "detached source before bounds");
  let badDestination = false;
  try { device.queue.writeBuffer(buffer, -1, new Uint8Array(2)); } catch (error) { badDestination = error instanceof TypeError; }
  check(badDestination, "destination conversion before source size validation");
  let invalidSize = false;
  try { device.queue.writeBuffer(buffer, 0, new Uint8Array(2)); } catch (error) {
    invalidSize = error instanceof DOMException && error.name === "OperationError";
  }
  check(invalidSize, "source copy size must be multiple of four");
  let invalidMappedSize = false;
  try { device.createBuffer({ size: 2, usage: GPUBufferUsage.COPY_SRC, mappedAtCreation: true }); } catch (error) {
    invalidMappedSize = error instanceof RangeError;
  }
  check(invalidMappedSize, "mapped-at-creation size conversion");
  await device.queue.onSubmittedWorkDone();
  buffer.destroy();
  device.destroy();
  console.log("webgpu validation: ok");
}

await main();
