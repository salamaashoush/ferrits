// Animometer, the WebGPU samples' draw-call benchmark, on a native window.
//
// A port of `sample/animometer` from `webgpu/webgpu-samples`, structured the
// way that one is and drawing what it draws: one triangle per bind group,
// twenty thousand of them by default, each with its own uniform slice. The
// two numbers it reports are the two that sample reports, and they mean the
// same thing, which is what makes the comparison a comparison:
//
//   - **Avg Javascript** is the processor time inside `doDraw`: acquiring the
//     texture, encoding the pass and submitting it. This is the binding's
//     cost and nothing else's.
//   - **Avg Frame** is the wall time between frames, which the display paces
//     on both sides, so it says only whether either missed a vertical blank.
//
//     ferrits run --release benchmarks/webgpu/animometer.ts
//
// `FERRITS_TRIANGLES` is how many to draw, `FERRITS_FRAMES` how many frames to
// run, and `FERRITS_MODE` which of the sample's three paths to take:
// `bindgroups` is one bind group per triangle, `dynamic` is one bind group
// with a dynamic offset per triangle, and `bundles` records the whole pass
// once into a render bundle and executes that.

import { Window } from "ferrits:window";
import type { GPUFragmentState, GPUPrimitiveState, GPUVertexState } from "ferrits:webgpu";

const triangles = Number(process.env["FERRITS_TRIANGLES"] ?? "20000");
const frames = Number(process.env["FERRITS_FRAMES"] ?? "600");
const mode = process.env["FERRITS_MODE"] ?? "bindgroups";
if (mode !== "bindgroups" && mode !== "dynamic" && mode !== "bundles") {
  throw new Error(`FERRITS_MODE is bindgroups, dynamic or bundles, not ${mode}`);
}

const adapter = await navigator.gpu.requestAdapter();
if (adapter === null) throw new Error("WebGPU adapter required");
const device = await adapter.requestDevice();

const window = new Window({ width: 960, height: 540, title: "salama animometer" });
const context = navigator.gpu.getContext(window);
const format = navigator.gpu.getPreferredCanvasFormat();
context.configure({ device, format, alphaMode: "opaque" });

const timeBindGroupLayout = device.createBindGroupLayout({
  entries: [{ binding: 0, visibility: GPUShaderStage.VERTEX,
    buffer: { type: "uniform", minBindingSize: 4 } }],
});
const bindGroupLayout = device.createBindGroupLayout({
  entries: [{ binding: 0, visibility: GPUShaderStage.VERTEX,
    buffer: { type: "uniform", minBindingSize: 20 } }],
});
const dynamicBindGroupLayout = device.createBindGroupLayout({
  entries: [{ binding: 0, visibility: GPUShaderStage.VERTEX,
    buffer: { type: "uniform", hasDynamicOffset: true, minBindingSize: 20 } }],
});

const vec4Size = 16;
const shader = device.createShaderModule({ code: `
struct Time { value : f32 }
struct Uniforms {
  scale : f32,
  offsetX : f32,
  offsetY : f32,
  scalar : f32,
  scalarOffset : f32,
}

@binding(0) @group(0) var<uniform> time : Time;
@binding(0) @group(1) var<uniform> uniforms : Uniforms;

struct VertexOutput {
  @builtin(position) Position : vec4f,
  @location(0) v_color : vec4f,
}

@vertex
fn vert_main(
  @location(0) position : vec4f,
  @location(1) color : vec4f
) -> VertexOutput {
  var fade = (uniforms.scalarOffset + time.value * uniforms.scalar / 10.0) % 1.0;
  if (fade < 0.5) {
    fade = fade * 2.0;
  } else {
    fade = (1.0 - fade) * 2.0;
  }
  var xpos = position.x * uniforms.scale;
  var ypos = position.y * uniforms.scale;
  var angle = 3.14159 * 2.0 * fade;
  var xrot = xpos * cos(angle) - ypos * sin(angle);
  var yrot = xpos * sin(angle) + ypos * cos(angle);
  xpos = xrot + uniforms.offsetX;
  ypos = yrot + uniforms.offsetY;

  var output : VertexOutput;
  output.v_color = vec4(fade, 1.0 - fade, 0.0, 1.0) + color;
  output.Position = vec4(xpos, ypos, 0.0, 1.0);
  return output;
}

@fragment
fn frag_main(@location(0) v_color : vec4f) -> @location(0) vec4f {
  return v_color;
}
` });

const vertex: GPUVertexState = {
  module: shader,
  buffers: [{
    arrayStride: 2 * vec4Size,
    stepMode: "vertex",
    attributes: [
      { shaderLocation: 0, offset: 0, format: "float32x4" },
      { shaderLocation: 1, offset: vec4Size, format: "float32x4" },
    ],
  }],
};
const fragment: GPUFragmentState = { module: shader, targets: [{ format }] };
const primitive: GPUPrimitiveState = { topology: "triangle-list", frontFace: "ccw", cullMode: "none" };

const pipeline = device.createRenderPipeline({
  layout: device.createPipelineLayout({ bindGroupLayouts: [timeBindGroupLayout, bindGroupLayout] }),
  vertex, fragment, primitive,
});
const dynamicPipeline = device.createRenderPipeline({
  layout: device.createPipelineLayout({ bindGroupLayouts: [timeBindGroupLayout, dynamicBindGroupLayout] }),
  vertex, fragment, primitive,
});

const vertexBuffer = device.createBuffer({
  size: 2 * 3 * vec4Size,
  usage: GPUBufferUsage.VERTEX,
  mappedAtCreation: true,
});
new Float32Array(vertexBuffer.getMappedRange()).set([
  0, 0.1, 0, 1, /**/ 1, 0, 0, 1,
  -0.1, -0.1, 0, 1, /**/ 0, 1, 0, 1,
  0.1, -0.1, 0, 1, /**/ 0, 0, 1, 1,
]);
vertexBuffer.unmap();

const uniformBytes = 20;
const alignedUniformBytes = Math.ceil(uniformBytes / 256) * 256;
const alignedUniformFloats = alignedUniformBytes / 4;
const uniformBuffer = device.createBuffer({
  size: Math.max(triangles, 1) * alignedUniformBytes + 4,
  usage: GPUBufferUsage.COPY_DST | GPUBufferUsage.UNIFORM,
});
const uniformBufferData = new Float32Array(triangles * alignedUniformFloats);
const bindGroups: GPUBindGroup[] = new Array(triangles);
for (let i = 0; i < triangles; ++i) {
  uniformBufferData[alignedUniformFloats * i + 0] = Math.random() * 0.2 + 0.2;
  uniformBufferData[alignedUniformFloats * i + 1] = 0.9 * 2 * (Math.random() - 0.5);
  uniformBufferData[alignedUniformFloats * i + 2] = 0.9 * 2 * (Math.random() - 0.5);
  uniformBufferData[alignedUniformFloats * i + 3] = Math.random() * 1.5 + 0.5;
  uniformBufferData[alignedUniformFloats * i + 4] = Math.random() * 10;
  bindGroups[i] = device.createBindGroup({
    layout: bindGroupLayout,
    entries: [{ binding: 0,
      resource: { buffer: uniformBuffer, offset: i * alignedUniformBytes, size: 24 } }],
  });
}

const dynamicBindGroup = device.createBindGroup({
  layout: dynamicBindGroupLayout,
  entries: [{ binding: 0, resource: { buffer: uniformBuffer, offset: 0, size: 24 } }],
});
const timeOffset = triangles * alignedUniformBytes;
const timeBindGroup = device.createBindGroup({
  layout: timeBindGroupLayout,
  entries: [{ binding: 0, resource: { buffer: uniformBuffer, offset: timeOffset, size: 4 } }],
});

device.queue.writeBuffer(uniformBuffer, 0, uniformBufferData);

// Decided once, the way the C reads an enumeration: comparing the spelling
// inside the loop is twenty thousand string compares a frame and measures
// this file rather than the binding.
const dynamic = mode === "dynamic";

function recordRenderPass(pass: GPURenderBundleEncoder | GPURenderPassEncoder): void {
  pass.setPipeline(dynamic ? dynamicPipeline : pipeline);
  pass.setVertexBuffer(0, vertexBuffer);
  pass.setBindGroup(0, timeBindGroup);
  const dynamicOffsets = [0];
  for (let i = 0; i < triangles; ++i) {
    if (dynamic) {
      dynamicOffsets[0] = i * alignedUniformBytes;
      pass.setBindGroup(1, dynamicBindGroup, dynamicOffsets);
    } else {
      pass.setBindGroup(1, bindGroups[i]!);
    }
    pass.draw(3);
  }
}

let bundle: GPURenderBundle | null = null;
if (mode === "bundles") {
  const encoder = device.createRenderBundleEncoder({ colorFormats: [format] });
  recordRenderPass(encoder);
  bundle = encoder.finish();
}

const uniformTime = new Float32Array([0]);
let jsTimeAvg: number | null = null;
let frameTimeAvg: number | null = null;
let previousTimestamp: number | null = null;
let drawn = 0;
const startedAt = performance.now();

for (let i = 0; i < frames; ++i) {
  if (await window.nextFrame() === null) break;
  const timestamp = performance.now();
  const frameTime = previousTimestamp === null ? 0 : timestamp - previousTimestamp;
  previousTimestamp = timestamp;

  const start = performance.now();
  uniformTime[0] = (timestamp - startedAt) / 1000;
  device.queue.writeBuffer(uniformBuffer, timeOffset, uniformTime);

  const encoder = device.createCommandEncoder();
  const pass = encoder.beginRenderPass({
    colorAttachments: [{ view: context.getCurrentTexture().createView(),
      clearValue: [0, 0, 0, 1], loadOp: "clear", storeOp: "store" }],
  });
  if (bundle !== null) pass.executeBundles([bundle]);
  else recordRenderPass(pass);
  pass.end();
  device.queue.submit([encoder.finish()]);
  const jsTime = performance.now() - start;

  // The sample's own smoothing, so the two report the same kind of average.
  if (frameTimeAvg === null) frameTimeAvg = frameTime;
  if (jsTimeAvg === null) jsTimeAvg = jsTime;
  const w = 0.2;
  frameTimeAvg = (1 - w) * frameTimeAvg + w * frameTime;
  jsTimeAvg = (1 - w) * jsTimeAvg + w * jsTime;
  drawn++;
}

console.log(`animometer: ${triangles} triangles, ${mode}, ${drawn} frames`);
console.log(`Avg Javascript: ${(jsTimeAvg ?? 0).toFixed(2)} ms`);
console.log(`Avg Frame: ${(frameTimeAvg ?? 0).toFixed(2)} ms`);

context.unconfigure();
uniformBuffer.destroy();
vertexBuffer.destroy();
window.close();
device.destroy();
