// WebGPU in a page: the same package, the same program, the browser's own
// `navigator.gpu` underneath instead of Dawn.
//
// A browser without WebGPU, or one whose adapter request answers null, says
// so on its own line rather than failing: the check beside this reads that as
// a skip, because a headless Chrome with no GPU is not a broken binding.

import { gpu, GPUBufferUsage, GPUMapMode, GPUValidationError } from "ferrits:webgpu";
import { importExternalTexture, copyExternalImageToTexture } from "ferrits:webgpu/browser";

function check(value: boolean, message: string): void {
  if (!value) throw new Error(message);
}

// The page's own spelling: no import, `navigator.gpu` and the constant
// namespaces as globals, answering the object the export answers.
check(navigator.gpu === gpu, "the global and the export are the same GPU");
check(GPUShaderStage.COMPUTE === 4, "a constant namespace is a global too");

// The two members whose sources are a page's. A native build refuses to name
// their handles, so the IDL check runs without them and this is where they
// are held to existing; naming them is what a compile proves.
const external = [importExternalTexture, copyExternalImageToTexture];
check(external.length === 2, "the two external-image members are declared");

const adapter = await gpu.requestAdapter();
if (adapter === null) {
  console.log("webgpu page: unavailable");
} else {
  const device = await adapter.requestDevice({ label: "salama page" });
  check(device.features.has("core-features-and-limits"), "core features");
  check(device.limits.maxBindGroups >= 4, "core limits");
  check(gpu.getPreferredCanvasFormat().length > 0, "a preferred canvas format");

  device.pushErrorScope("validation");
  const shader = device.createShaderModule({ label: "page", code: `
    @group(0) @binding(0) var<storage, read_write> values: array<u32, 8>;
    @compute @workgroup_size(1) fn main(@builtin(global_invocation_id) id: vec3u) {
      values[id.x] = values[id.x] * 3u + 1u;
    }
  ` });
  const info = await shader.getCompilationInfo();
  for (const message of info.messages) check(message.type !== "error", "the shader compiles");

  const pipeline = await device.createComputePipelineAsync({ label: "page",
    layout: "auto", compute: { module: shader } });
  const storage = device.createBuffer({ size: 32,
    usage: GPUBufferUsage.STORAGE | GPUBufferUsage.COPY_DST | GPUBufferUsage.COPY_SRC });
  const readback = device.createBuffer({ size: 32, usage: GPUBufferUsage.COPY_DST | GPUBufferUsage.MAP_READ });
  const input = new Uint32Array([0, 1, 2, 3, 4, 5, 6, 7]);
  device.queue.writeBuffer(storage, 0, input);
  const group = device.createBindGroup({ layout: pipeline.getBindGroupLayout(0),
    entries: [{ binding: 0, resource: { buffer: storage } }] });
  const encoder = device.createCommandEncoder({ label: "page" });
  const pass = encoder.beginComputePass();
  pass.setPipeline(pipeline);
  pass.setBindGroup(0, group);
  pass.dispatchWorkgroups(8);
  pass.end();
  encoder.copyBufferToBuffer(storage, readback);
  device.queue.submit([encoder.finish()]);
  check(await device.popErrorScope() === null, "a page's compute pass is valid");

  await readback.mapAsync(GPUMapMode.READ);
  const output = new Uint32Array(readback.getMappedRange());
  for (let i = 0; i < input.length; i++) check(output[i] === i * 3 + 1, "the page computed the same answer");
  readback.unmap();

  // An error the page reports rather than swallows, through the handler and
  // the listener both.
  let handled = 0;
  device.onuncapturederror = event => { if (event.error instanceof GPUValidationError) handled++; };
  device.createShaderModule({ code: "not wgsl at all" });
  await device.queue.onSubmittedWorkDone();
  await new Promise<void>(resolve => { setTimeout(resolve, 20); });
  check(handled === 1, "an uncaptured error reaches the page's handler");

  const lost = device.lost;
  device.destroy();
  const reason = await lost;
  check(reason.reason === "destroyed", "a destroyed device is lost with a reason");
  storage.destroy();
  readback.destroy();
  console.log("webgpu page: ok");
}
