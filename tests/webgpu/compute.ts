import { gpu, GPUBufferUsage, GPUMapMode, GPUValidationError } from "ferrits:webgpu";

function check(value: boolean, message: string): void {
  if (!value) throw new Error(message);
}

async function main(): Promise<void> {
  const adapter = await gpu.requestAdapter();
  if (adapter === null) throw new Error("WebGPU adapter required");
  const device = await adapter.requestDevice();
  device.pushErrorScope("validation");
  const shader = device.createShaderModule({ label: "storage compute", code: `
    @group(0) @binding(0) var<storage, read_write> words: array<u32>;
    override factor: u32 = 1u;
    @compute @workgroup_size(8)
    fn transform(@builtin(global_invocation_id) id: vec3u) {
      if (id.x < arrayLength(&words)) { words[id.x] = words[id.x] * factor + id.x; }
    }
  ` });
  const pipeline = device.createComputePipeline({ layout: "auto", compute: { module: shader, constants: { factor: 7 } } });
  const storage = device.createBuffer({ size: 256, usage: GPUBufferUsage.STORAGE | GPUBufferUsage.COPY_DST | GPUBufferUsage.COPY_SRC });
  const readback = device.createBuffer({ size: 256, usage: GPUBufferUsage.MAP_READ | GPUBufferUsage.COPY_DST });
  const input = new Uint32Array(64);
  for (let i = 0; i < input.length; i++) input[i] = i * 3 + 5;
  device.queue.writeBuffer(storage, 0, input);
  const group = device.createBindGroup({ layout: pipeline.getBindGroupLayout(0), entries: [{ binding: 0, resource: { buffer: storage } }] });
  const encoder = device.createCommandEncoder();
  const pass = encoder.beginComputePass();
  pass.setPipeline(pipeline);
  const detachedOffsets = new Uint32Array(1);
  detachedOffsets.buffer.transfer();
  let detached = false;
  try { pass.setBindGroup(0, null, detachedOffsets, 0, 0); } catch (error) { detached = error instanceof TypeError; }
  check(detached, "detached dynamic offsets refused before encoding");
  const resizable = new ArrayBuffer(16, { maxByteLength: 32 });
  const outOfBounds = new Uint32Array(resizable, 8, 2);
  resizable.resize(4);
  let invalidView = false;
  try { pass.setBindGroup(0, null, outOfBounds, 0, 0); } catch (error) { invalidView = error instanceof TypeError; }
  check(invalidView, "out-of-bounds dynamic offsets refused");
  let invalidRange = false;
  try { pass.setBindGroup(0, null, new Uint32Array(1), 2, 0); } catch (error) { invalidRange = error instanceof RangeError; }
  check(invalidRange, "dynamic offset bounds");
  pass.setBindGroup(0, group);
  pass.dispatchWorkgroups(8);
  pass.end();
  encoder.copyBufferToBuffer(storage, 0, readback, 0, 256);
  device.queue.submit([encoder.finish()]);
  check(await device.popErrorScope() === null, "valid compute pipeline and dispatch");
  await readback.mapAsync(GPUMapMode.READ);
  const output = new Uint32Array(readback.getMappedRange());
  check(output.length === input.length, "compute output length");
  for (let i = 0; i < output.length; i++) check(output[i] === input[i]! * 7 + i, "GPU compute result");
  readback.unmap();
  check(output.length === 0, "compute mapping detached");
  const indirect = device.createBuffer({ size: 12, usage: GPUBufferUsage.INDIRECT | GPUBufferUsage.COPY_DST });
  device.queue.writeBuffer(indirect, 0, new Uint32Array([8, 1, 1]));
  const indirectEncoder = device.createCommandEncoder();
  const indirectPass = indirectEncoder.beginComputePass();
  indirectPass.setPipeline(pipeline);
  indirectPass.setBindGroup(0, group, new Uint32Array(2), 1, 0);
  indirectPass.dispatchWorkgroupsIndirect(indirect, 0);
  indirectPass.end();
  indirectEncoder.copyBufferToBuffer(storage, 0, readback, 0, 256);
  device.queue.submit([indirectEncoder.finish()]);
  await readback.mapAsync(GPUMapMode.READ);
  const twice = new Uint32Array(readback.getMappedRange());
  for (let i = 0; i < twice.length; i++) check(twice[i] === (input[i]! * 7 + i) * 7 + i, "indirect GPU result");
  readback.unmap();
  device.pushErrorScope("validation");
  device.createShaderModule({ code: "invalid WGSL" });
  check(await device.popErrorScope() instanceof GPUValidationError, "shader validation scope");
  await device.queue.onSubmittedWorkDone();
  storage.destroy();
  indirect.destroy();
  readback.destroy();
  device.destroy();
  console.log("webgpu compute: ok");
}

await main();
