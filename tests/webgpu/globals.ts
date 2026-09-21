// The same surface with nothing imported, which is what a program written for
// a page or for Deno looks like: `navigator.gpu`, the constant namespaces and
// every interface by its own name. The loader carries the library because the
// names are unresolved here, so this file and `compute.ts` reach one
// implementation by two spellings.
//
// Nothing in it is this project's, which is the point: `deno run
// --unstable-webgpu tests/webgpu/globals.ts` prints the same line.

function check(value: boolean, message: string): void {
  if (!value) throw new Error(message);
}

async function doubled(buffer: GPUBuffer): Promise<number> {
  await buffer.mapAsync(GPUMapMode.READ);
  const first = new Uint32Array(buffer.getMappedRange())[0]!;
  buffer.unmap();
  return first;
}

async function main(): Promise<void> {
  const adapter = await navigator.gpu.requestAdapter({ powerPreference: "high-performance" });
  if (adapter === null) throw new Error("WebGPU adapter required");
  check(adapter instanceof GPUAdapter, "an adapter is a GPUAdapter");
  check(navigator.gpu instanceof GPU, "the navigator's gpu is a GPU");
  check(navigator.gpu.getPreferredCanvasFormat().length > 0, "a preferred canvas format");

  // The constant namespaces are objects on the global, and their values are
  // the specification's own.
  check(GPUBufferUsage.MAP_READ === 1 && GPUBufferUsage.STORAGE === 128, "buffer usage");
  check(GPUMapMode.READ === 1 && GPUMapMode.WRITE === 2, "map mode");
  check(GPUShaderStage.COMPUTE === 4, "shader stage");
  check(GPUTextureUsage.RENDER_ATTACHMENT === 16, "texture usage");
  check(GPUColorWrite.ALL === 15, "colour write");

  const device: GPUDevice = await adapter.requestDevice({ label: "salama globals" });
  check(device instanceof GPUDevice, "a device is a GPUDevice");
  check(device.queue instanceof GPUQueue, "a queue is a GPUQueue");

  device.pushErrorScope("validation");
  device.createShaderModule({ code: "not wgsl at all" });
  const failed = await device.popErrorScope();
  check(failed instanceof GPUValidationError, "a validation error is a GPUValidationError");
  check(failed instanceof GPUError, "and is a GPUError");

  const layout: GPUBindGroupLayout = device.createBindGroupLayout({
    entries: [{ binding: 0, visibility: GPUShaderStage.COMPUTE, buffer: { type: "storage" } }],
  });
  const shader: GPUShaderModule = device.createShaderModule({ code: `
    @group(0) @binding(0) var<storage, read_write> values: array<u32, 4>;
    @compute @workgroup_size(1) fn main() { values[0] = values[0] + 41u; }
  ` });
  const pipeline: GPUComputePipeline = device.createComputePipeline({
    layout: device.createPipelineLayout({ bindGroupLayouts: [layout] }),
    compute: { module: shader },
  });
  const storage = device.createBuffer({ size: 16,
    usage: GPUBufferUsage.STORAGE | GPUBufferUsage.COPY_SRC | GPUBufferUsage.COPY_DST });
  const readback = device.createBuffer({ size: 16,
    usage: GPUBufferUsage.COPY_DST | GPUBufferUsage.MAP_READ });
  device.queue.writeBuffer(storage, 0, new Uint32Array([1, 0, 0, 0]));

  const encoder: GPUCommandEncoder = device.createCommandEncoder();
  const pass: GPUComputePassEncoder = encoder.beginComputePass();
  pass.setPipeline(pipeline);
  pass.setBindGroup(0, device.createBindGroup({ layout,
    entries: [{ binding: 0, resource: { buffer: storage } }] }));
  pass.dispatchWorkgroups(1);
  pass.end();
  encoder.copyBufferToBuffer(storage, readback);
  device.queue.submit([encoder.finish()]);
  check(await doubled(readback) === 42, "the dispatch ran and the readback holds its answer");

  const lost = device.lost;
  device.destroy();
  const info = await lost;
  check(info instanceof GPUDeviceLostInfo, "the loss is a GPUDeviceLostInfo");
  check(info.reason === "destroyed", "destroying a device loses it with a reason");
  storage.destroy();
  readback.destroy();
  console.log("webgpu globals: ok");
}

await main();
