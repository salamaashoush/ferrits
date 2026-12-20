import { gpu, GPUBufferUsage, GPUShaderStage, GPUTextureUsage, GPUValidationError } from "ferrits:webgpu";

function check(value: boolean, message: string): void {
  if (!value) throw new Error(message);
}

async function main(): Promise<void> {
  const adapter = await gpu.requestAdapter();
  if (adapter === null) throw new Error("WebGPU adapter required");
  const device = await adapter.requestDevice();

  device.pushErrorScope("validation");
  const layout = device.createBindGroupLayout({ label: "salama layout", entries: [
    { binding: 0, visibility: GPUShaderStage.COMPUTE, buffer: { type: "storage", minBindingSize: 16 } },
    { binding: 1, visibility: GPUShaderStage.COMPUTE, buffer: { type: "uniform", hasDynamicOffset: true } },
    { binding: 2, visibility: GPUShaderStage.FRAGMENT, sampler: { type: "filtering" } },
    { binding: 3, visibility: GPUShaderStage.FRAGMENT, texture: { sampleType: "float", viewDimension: "2d" } },
    { binding: 4, visibility: GPUShaderStage.COMPUTE, storageTexture: { access: "write-only", format: "rgba8unorm" } },
  ] });
  check(layout.label === "salama layout", "bind group layout label");
  const pipelineLayout = device.createPipelineLayout({ label: "salama pipeline layout", bindGroupLayouts: [layout] });
  check(pipelineLayout.label === "salama pipeline layout", "pipeline layout label");
  check(await device.popErrorScope() === null, "explicit layouts are valid");

  const storage = device.createBuffer({ size: 64, usage: GPUBufferUsage.STORAGE });
  const uniform = device.createBuffer({ size: 512, usage: GPUBufferUsage.UNIFORM });
  const sampler = device.createSampler({ magFilter: "linear", minFilter: "linear" });
  const sampled = device.createTexture({ size: [8, 8], format: "rgba8unorm",
    usage: GPUTextureUsage.TEXTURE_BINDING | GPUTextureUsage.COPY_DST });
  const written = device.createTexture({ size: [8, 8], format: "rgba8unorm",
    usage: GPUTextureUsage.STORAGE_BINDING });

  device.pushErrorScope("validation");
  const group = device.createBindGroup({ label: "salama group", layout, entries: [
    { binding: 0, resource: { buffer: storage } },
    { binding: 1, resource: { buffer: uniform, size: 32 } },
    { binding: 2, resource: sampler },
    { binding: 3, resource: sampled.createView() },
    { binding: 4, resource: written.createView() },
  ] });
  check(group.label === "salama group", "bind group label");
  check(await device.popErrorScope() === null, "every resource kind binds");

  // The layout is the contract: a buffer where the layout named a sampler is
  // the error the explicit form exists to catch.
  device.pushErrorScope("validation");
  device.createBindGroup({ layout, entries: [
    { binding: 0, resource: { buffer: storage } },
    { binding: 1, resource: { buffer: uniform, size: 32 } },
    { binding: 2, resource: { buffer: storage } },
    { binding: 3, resource: sampled.createView() },
    { binding: 4, resource: written.createView() },
  ] });
  check(await device.popErrorScope() instanceof GPUValidationError, "a buffer is not a sampler");

  // An entry naming two resources, or none, is a TypeError before the
  // runtime sees it.
  let refused = 0;
  try {
    device.createBindGroupLayout({ entries: [{ binding: 0, visibility: GPUShaderStage.COMPUTE }] });
  } catch (error) { if (error instanceof TypeError) refused++; }
  try {
    device.createBindGroupLayout({ entries: [{ binding: 0, visibility: GPUShaderStage.COMPUTE,
      buffer: { type: "storage" }, sampler: { type: "filtering" } }] });
  } catch (error) { if (error instanceof TypeError) refused++; }
  check(refused === 2, "an entry names exactly one resource");

  // A pipeline built against the explicit layout, and a dispatch through it.
  const shader = device.createShaderModule({ code: `
    @group(0) @binding(0) var<storage, read_write> values: array<u32, 4>;
    @group(0) @binding(1) var<uniform> scale: vec4u;
    @group(0) @binding(4) var surface: texture_storage_2d<rgba8unorm, write>;
    @compute @workgroup_size(1) fn main(@builtin(global_invocation_id) id: vec3u) {
      values[id.x] = values[id.x] + scale.x;
      textureStore(surface, vec2i(0, 0), vec4f(1.0, 0.0, 0.0, 1.0));
    }
  ` });
  device.pushErrorScope("validation");
  const pipeline = device.createComputePipeline({ label: "salama compute", layout: pipelineLayout,
    compute: { module: shader } });
  check(pipeline.label === "salama compute", "pipeline over an explicit layout");
  const encoder = device.createCommandEncoder();
  const pass = encoder.beginComputePass();
  pass.setPipeline(pipeline);
  // Each entry of a `number[]` is an `[EnforceRange] unsigned long`, checked
  // where it is read rather than wrapped.
  let wide = "";
  try { pass.setBindGroup(0, group, [2 ** 32]); } catch (e) { wide = (e as Error).name; }
  check(wide === "TypeError", "an offset past 32 bits is a TypeError: " + wide);
  pass.setBindGroup(0, group, [256]);
  pass.dispatchWorkgroups(4);
  pass.end();
  device.queue.submit([encoder.finish()]);
  check(await device.popErrorScope() === null, "a dynamic offset through the explicit layout");
  await device.queue.onSubmittedWorkDone();

  storage.destroy();
  uniform.destroy();
  sampled.destroy();
  written.destroy();
  device.destroy();
  console.log("webgpu layouts: ok");
}

await main();
