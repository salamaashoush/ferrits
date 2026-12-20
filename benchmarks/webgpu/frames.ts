// A WebGPU frame loop on a native window, against the C program beside it.
//
// Presentation is FIFO on both sides, so the display paces them and frames per
// second says only that neither missed a vertical blank. What the comparison
// is about is the two numbers under it: how many of the frames drawn reached
// the surface, and how much processor time one frame costs.
//
//     ferrits run --release benchmarks/webgpu/frames.ts
//
// `FERRITS_WEBGPU_FRAMES` is how many frames to draw, 600 by default, and
// `FERRITS_WEBGPU_DRAWS` how many draw calls each frame carries, one by
// default: what a complex scene costs is that call repeated.

import { Window } from "ferrits:window";
import { gpu, GPUBufferUsage } from "ferrits:webgpu";

const total = Number(process.env["FERRITS_WEBGPU_FRAMES"] ?? "600");
const draws = Number(process.env["FERRITS_WEBGPU_DRAWS"] ?? "1");
const adapter = await gpu.requestAdapter();
if (adapter === null) throw new Error("WebGPU adapter required");
const device = await adapter.requestDevice();
const window = new Window({ width: 960, height: 540, title: "salama webgpu frames" });
const context = gpu.getContext(window);
const format = gpu.getPreferredCanvasFormat();
context.configure({ device, format, alphaMode: "opaque" });

const shader = device.createShaderModule({ code: `
  @group(0) @binding(0) var<uniform> tint: vec4f;
  @vertex fn vertex(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
    let corners = array(vec2f(-1.0, -1.0), vec2f(3.0, -1.0), vec2f(-1.0, 3.0));
    return vec4f(corners[i], 0.0, 1.0);
  }
  @fragment fn fragment() -> @location(0) vec4f { return tint; }
` });
const pipeline = device.createRenderPipeline({ layout: "auto",
  vertex: { module: shader }, fragment: { module: shader, targets: [{ format }] } });
const uniform = device.createBuffer({ size: 16, usage: GPUBufferUsage.UNIFORM | GPUBufferUsage.COPY_DST });
const bindGroup = device.createBindGroup({ layout: pipeline.getBindGroupLayout(0),
  entries: [{ binding: 0, resource: { buffer: uniform } }] });
const tint = new Float32Array([0, 0, 0, 1]);

let presented = 0;
let repeats = 0;
let previous: unknown = null;
const before = process.cpuUsage();
const start = performance.now();
for (let frame = 0; frame < total; frame++) {
  if (await window.nextFrame() === null) break;
  const texture = context.getCurrentTexture();
  if (texture === previous) repeats++; else presented++;
  previous = texture;
  tint[0] = (frame % 120) / 120;
  tint[1] = 0.25;
  tint[2] = 1 - (frame % 120) / 120;
  device.queue.writeBuffer(uniform, 0, tint);
  const encoder = device.createCommandEncoder();
  const pass = encoder.beginRenderPass({ colorAttachments: [{ view: texture.createView(),
    clearValue: [0, 0, 0, 1], loadOp: "clear", storeOp: "store" }] });
  pass.setPipeline(pipeline);
  pass.setBindGroup(0, bindGroup);
  for (let draw = 0; draw < draws; draw++) pass.draw(3);
  pass.end();
  device.queue.submit([encoder.finish()]);
}
const seconds = (performance.now() - start) / 1000;
const used = process.cpuUsage(before);
const cpuMicros = used.user + used.system;

console.log(`frames:    ${presented} presented, ${repeats} reused in ${seconds.toFixed(2)}s`);
console.log(`rate:      ${(presented / seconds).toFixed(1)} fps`);
console.log(`processor: ${(cpuMicros / Math.max(presented, 1)).toFixed(1)} us per frame`);
context.unconfigure();
uniform.destroy();
window.close();
device.destroy();
