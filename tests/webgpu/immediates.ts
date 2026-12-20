import { gpu, GPUBufferUsage, GPUShaderStage, GPUMapMode } from "ferrits:webgpu";
const adapter = await gpu.requestAdapter();
if (adapter === null) throw new Error("no adapter");
const device = await adapter.requestDevice();
function check(value: boolean, message: string): void {
  if (!value) throw new Error(message);
}
check(device.limits.maxImmediateSize >= 16, "the device reports an immediate block");
const layout = device.createBindGroupLayout({ entries: [
  { binding: 0, visibility: GPUShaderStage.COMPUTE, buffer: { type: "storage" } },
] });
const pipelineLayout = device.createPipelineLayout({ bindGroupLayouts: [layout], immediateSize: 16 });
const shader = device.createShaderModule({ code: `
  var<immediate> offset: vec4u;
  @group(0) @binding(0) var<storage, read_write> values: array<u32, 4>;
  @compute @workgroup_size(1) fn main(@builtin(global_invocation_id) id: vec3u) {
    values[id.x] = offset.x + id.x;
  }
` });
device.pushErrorScope("validation");
const pipeline = device.createComputePipeline({ layout: pipelineLayout, compute: { module: shader } });
const storage = device.createBuffer({ size: 16, usage: GPUBufferUsage.STORAGE | GPUBufferUsage.COPY_SRC });
const readback = device.createBuffer({ size: 16, usage: GPUBufferUsage.COPY_DST | GPUBufferUsage.MAP_READ });
const group = device.createBindGroup({ layout, entries: [{ binding: 0, resource: { buffer: storage } }] });
const encoder = device.createCommandEncoder();
const pass = encoder.beginComputePass();
pass.setPipeline(pipeline);
pass.setBindGroup(0, group);
pass.setImmediates(0, new Uint32Array([7, 0, 0, 0]));
pass.dispatchWorkgroups(4);
pass.end();
encoder.copyBufferToBuffer(storage, readback);
device.queue.submit([encoder.finish()]);
const error = await device.popErrorScope();
check(error === null, "an immediate block is valid");
await readback.mapAsync(GPUMapMode.READ);
const values = new Uint32Array(readback.getMappedRange());
for (let i = 0; i < 4; i++) check(values[i] === 7 + i, "the shader read the immediate block");
readback.unmap();
// A source range the block cannot hold is an error rather than a truncation.
let refused = false;
const second = device.createCommandEncoder();
const secondPass = second.beginComputePass();
try { secondPass.setImmediates(0, new Uint32Array([1, 2, 3]), 1, 3); }
catch (error) { refused = error instanceof DOMException; }
secondPass.end();
check(refused, "a source range past the end is refused");
storage.destroy(); readback.destroy(); device.destroy();
console.log("webgpu immediates: ok");
