// Ten thousand lit cubes, one draw call, on a native window.
//
// What it is for is the shape a real renderer has: a vertex and an index
// buffer, per-instance data in a storage buffer, a sampled texture and its
// sampler, a depth attachment, four-sample multisampling with a resolve into
// the surface texture, and a uniform the camera writes every frame. The
// window's size drives the attachments, so a resize rebuilds them.
//
//     ferrits run --release examples/webgpu/cubes.ts
//
// `FERRITS_CUBES` is how many cubes, and `FERRITS_FRAMES` how many frames to
// draw before it closes; both have defaults.

import { Window } from "ferrits:window";
import { gpu, GPUBufferUsage, GPUTextureUsage, type GPUDevice, type GPUTexture,
  type GPUTextureView, type GPUTextureFormat } from "ferrits:webgpu";

const COUNT = Number(process.env["FERRITS_CUBES"] ?? "10000");
const FRAMES = Number(process.env["FERRITS_FRAMES"] ?? "600");
const SAMPLES = 4;

const SHADER = `
struct Camera { viewProjection: mat4x4f, light: vec4f }
struct Instance { offset: vec4f, tint: vec4f }

@group(0) @binding(0) var<uniform> camera: Camera;
@group(0) @binding(1) var<storage, read> instances: array<Instance>;
@group(0) @binding(2) var surface: texture_2d<f32>;
@group(0) @binding(3) var surfaceSampler: sampler;

struct Vertex {
  @builtin(position) position: vec4f,
  @location(0) normal: vec3f,
  @location(1) uv: vec2f,
  @location(2) tint: vec4f,
}

@vertex fn vertex(@location(0) position: vec3f, @location(1) normal: vec3f,
    @location(2) uv: vec2f, @builtin(instance_index) index: u32) -> Vertex {
  let instance = instances[index];
  let world = position * instance.offset.w + instance.offset.xyz;
  var out: Vertex;
  out.position = camera.viewProjection * vec4f(world, 1.0);
  out.normal = normal;
  out.uv = uv;
  out.tint = instance.tint;
  return out;
}

@fragment fn fragment(in: Vertex) -> @location(0) vec4f {
  let shade = clamp(dot(normalize(in.normal), normalize(camera.light.xyz)), 0.15, 1.0);
  let texel = textureSample(surface, surfaceSampler, in.uv);
  return vec4f(in.tint.rgb * texel.rgb * shade, 1.0);
}
`;

// Six faces, four corners each: position, normal, texture coordinate.
function cubeMesh(): { vertices: Float32Array; indices: Uint16Array } {
  const faces: number[][] = [
    [0, 0, 1, 0, 0, 1], [0, 0, -1, 0, 0, -1],
    [1, 0, 0, 1, 0, 0], [-1, 0, 0, -1, 0, 0],
    [0, 1, 0, 0, 1, 0], [0, -1, 0, 0, -1, 0],
  ];
  const vertices: number[] = [];
  const indices: number[] = [];
  for (let face = 0; face < faces.length; face++) {
    const n = faces[face]!;
    const normal = [n[3]!, n[4]!, n[5]!];
    // Two axes across the face, taken from whichever component the normal
    // does not use.
    const u = normal[0] !== 0 ? [0, 1, 0] : [1, 0, 0];
    const v = normal[1] !== 0 ? [0, 0, 1] : normal[0] !== 0 ? [0, 0, 1] : [0, 1, 0];
    for (let corner = 0; corner < 4; corner++) {
      const s = corner === 0 || corner === 3 ? -0.5 : 0.5;
      const t = corner < 2 ? -0.5 : 0.5;
      vertices.push(
        normal[0]! * 0.5 + u[0]! * s + v[0]! * t,
        normal[1]! * 0.5 + u[1]! * s + v[1]! * t,
        normal[2]! * 0.5 + u[2]! * s + v[2]! * t,
        normal[0]!, normal[1]!, normal[2]!,
        s + 0.5, t + 0.5,
      );
    }
    const base = face * 4;
    indices.push(base, base + 1, base + 2, base, base + 2, base + 3);
  }
  return { vertices: new Float32Array(vertices), indices: new Uint16Array(indices) };
}

function perspective(out: Float32Array, fov: number, aspect: number, near: number, far: number): void {
  const f = 1 / Math.tan(fov / 2);
  out.fill(0);
  out[0] = f / aspect;
  out[5] = f;
  out[10] = far / (near - far);
  out[11] = -1;
  out[14] = (far * near) / (near - far);
}

// A view matrix multiplied into the projection, written straight into the
// uniform's sixteen floats.
function viewProjection(out: Float32Array, projection: Float32Array,
    eye: [number, number, number], angle: number): void {
  const cos = Math.cos(angle), sin = Math.sin(angle);
  const forward = [-eye[0], -eye[1], -eye[2]];
  const length = Math.hypot(forward[0]!, forward[1]!, forward[2]!) || 1;
  const z = [-forward[0]! / length, -forward[1]! / length, -forward[2]! / length];
  const upX = [cos, 0, -sin];
  const x = [
    upX[1]! * z[2]! - upX[2]! * z[1]!,
    upX[2]! * z[0]! - upX[0]! * z[2]!,
    upX[0]! * z[1]! - upX[1]! * z[0]!,
  ];
  const xl = Math.hypot(x[0]!, x[1]!, x[2]!) || 1;
  x[0] = x[0]! / xl; x[1] = x[1]! / xl; x[2] = x[2]! / xl;
  const y = [
    z[1]! * x[2]! - z[2]! * x[1]!,
    z[2]! * x[0]! - z[0]! * x[2]!,
    z[0]! * x[1]! - z[1]! * x[0]!,
  ];
  const view = [
    x[0]!, y[0]!, z[0]!, 0,
    x[1]!, y[1]!, z[1]!, 0,
    x[2]!, y[2]!, z[2]!, 0,
    -(x[0]! * eye[0] + x[1]! * eye[1] + x[2]! * eye[2]),
    -(y[0]! * eye[0] + y[1]! * eye[1] + y[2]! * eye[2]),
    -(z[0]! * eye[0] + z[1]! * eye[1] + z[2]! * eye[2]),
    1,
  ];
  for (let row = 0; row < 4; row++) {
    for (let column = 0; column < 4; column++) {
      let sum = 0;
      for (let k = 0; k < 4; k++) sum += view[row * 4 + k]! * projection[k * 4 + column]!;
      out[row * 4 + column] = sum;
    }
  }
}

class Targets {
  depth: GPUTexture;
  colour: GPUTexture;
  depthView: GPUTextureView;
  colourView: GPUTextureView;

  constructor(device: GPUDevice, width: number, height: number, format: GPUTextureFormat) {
    this.depth = device.createTexture({ label: "depth", size: [width, height],
      format: "depth32float", sampleCount: SAMPLES, usage: GPUTextureUsage.RENDER_ATTACHMENT });
    this.colour = device.createTexture({ label: "multisampled colour", size: [width, height],
      format, sampleCount: SAMPLES, usage: GPUTextureUsage.RENDER_ATTACHMENT });
    this.depthView = this.depth.createView();
    this.colourView = this.colour.createView();
  }

  destroy(): void {
    this.depth.destroy();
    this.colour.destroy();
  }
}

const adapter = await gpu.requestAdapter({ powerPreference: "high-performance" });
if (adapter === null) throw new Error("this machine has no WebGPU adapter");
const device = await adapter.requestDevice({ label: "salama cubes" });
const window = new Window({ width: 1280, height: 720, title: "salama cubes", resizable: true });
const context = gpu.getContext(window);
const format = gpu.getPreferredCanvasFormat();
context.configure({ device, format, alphaMode: "opaque" });

const mesh = cubeMesh();
const vertexBuffer = device.createBuffer({ label: "cube vertices", size: mesh.vertices.byteLength,
  usage: GPUBufferUsage.VERTEX | GPUBufferUsage.COPY_DST });
device.queue.writeBuffer(vertexBuffer, 0, mesh.vertices);
const indexBuffer = device.createBuffer({ label: "cube indices", size: mesh.indices.byteLength,
  usage: GPUBufferUsage.INDEX | GPUBufferUsage.COPY_DST });
device.queue.writeBuffer(indexBuffer, 0, mesh.indices);

// Eight floats an instance: a position with its scale in w, and a tint.
const instances = new Float32Array(COUNT * 8);
for (let i = 0; i < COUNT; i++) {
  const angle = i * 0.61803398875 * Math.PI * 2;
  const radius = 3 + Math.sqrt(i) * 0.55;
  instances[i * 8] = Math.cos(angle) * radius;
  instances[i * 8 + 1] = Math.sin(i * 0.37) * 6;
  instances[i * 8 + 2] = Math.sin(angle) * radius;
  instances[i * 8 + 3] = 0.35 + (i % 7) * 0.05;
  instances[i * 8 + 4] = 0.35 + 0.65 * Math.abs(Math.sin(i * 0.11));
  instances[i * 8 + 5] = 0.35 + 0.65 * Math.abs(Math.sin(i * 0.19 + 1));
  instances[i * 8 + 6] = 0.35 + 0.65 * Math.abs(Math.sin(i * 0.29 + 2));
  instances[i * 8 + 7] = 1;
}
const instanceBuffer = device.createBuffer({ label: "instances", size: instances.byteLength,
  usage: GPUBufferUsage.STORAGE | GPUBufferUsage.COPY_DST });
device.queue.writeBuffer(instanceBuffer, 0, instances);

// A checker, written once and sampled by every face.
const CHECKER = 64;
const texels = new Uint8Array(CHECKER * CHECKER * 4);
for (let y = 0; y < CHECKER; y++) {
  for (let x = 0; x < CHECKER; x++) {
    const light = ((x >> 3) + (y >> 3)) % 2 === 0;
    const at = (y * CHECKER + x) * 4;
    texels[at] = light ? 235 : 90;
    texels[at + 1] = light ? 235 : 95;
    texels[at + 2] = light ? 240 : 110;
    texels[at + 3] = 255;
  }
}
const texture = device.createTexture({ label: "checker", size: [CHECKER, CHECKER], format: "rgba8unorm",
  usage: GPUTextureUsage.TEXTURE_BINDING | GPUTextureUsage.COPY_DST });
device.queue.writeTexture({ texture }, texels, { bytesPerRow: CHECKER * 4 }, [CHECKER, CHECKER]);
const sampler = device.createSampler({ label: "checker sampler", magFilter: "linear",
  minFilter: "linear", mipmapFilter: "linear", addressModeU: "repeat", addressModeV: "repeat" });

const uniform = device.createBuffer({ label: "camera", size: 96,
  usage: GPUBufferUsage.UNIFORM | GPUBufferUsage.COPY_DST });
const camera = new Float32Array(24);
camera[16] = 0.4; camera[17] = 1; camera[18] = 0.6; camera[19] = 0;

const shader = device.createShaderModule({ label: "cubes", code: SHADER });
const info = await shader.getCompilationInfo();
for (const message of info.messages) {
  if (message.type === "error") throw new Error(`WGSL ${message.lineNum}:${message.linePos}: ${message.message}`);
}

const pipeline = await device.createRenderPipelineAsync({
  label: "cubes",
  layout: "auto",
  vertex: {
    module: shader,
    buffers: [{ arrayStride: 32, attributes: [
      { shaderLocation: 0, offset: 0, format: "float32x3" },
      { shaderLocation: 1, offset: 12, format: "float32x3" },
      { shaderLocation: 2, offset: 24, format: "float32x2" },
    ] }],
  },
  fragment: { module: shader, targets: [{ format }] },
  primitive: { topology: "triangle-list", cullMode: "back" },
  depthStencil: { format: "depth32float", depthWriteEnabled: true, depthCompare: "less" },
  multisample: { count: SAMPLES },
});

const bindGroup = device.createBindGroup({
  label: "cubes",
  layout: pipeline.getBindGroupLayout(0),
  entries: [
    { binding: 0, resource: { buffer: uniform } },
    { binding: 1, resource: { buffer: instanceBuffer } },
    { binding: 2, resource: texture.createView() },
    { binding: 3, resource: sampler },
  ],
});

const projection = new Float32Array(16);
let targets = new Targets(device, window.pixelWidth, window.pixelHeight, format);
let width = window.pixelWidth;
let height = window.pixelHeight;
let frames = 0;
const start = performance.now();

while (!window.closed && frames < FRAMES) {
  const frame = await window.nextFrame();
  if (frame === null) break;
  for (;;) {
    const event = window.pollEvent();
    if (event === null) break;
    if (event.type === "keyDown" && (event.key === "Escape" || event.key === "q")) window.close();
  }
  if (window.closed) break;
  if (window.pixelWidth !== width || window.pixelHeight !== height) {
    width = window.pixelWidth;
    height = window.pixelHeight;
    targets.destroy();
    targets = new Targets(device, width, height, format);
  }

  const seconds = (performance.now() - start) / 1000;
  const eye: [number, number, number] = [Math.cos(seconds * 0.25) * 34, 14 + Math.sin(seconds * 0.4) * 6,
    Math.sin(seconds * 0.25) * 34];
  perspective(projection, Math.PI / 3, width / height, 0.1, 400);
  viewProjection(camera, projection, eye, seconds * 0.1);
  device.queue.writeBuffer(uniform, 0, camera);

  const surface = context.getCurrentTexture();
  const encoder = device.createCommandEncoder({ label: "frame" });
  const pass = encoder.beginRenderPass({
    colorAttachments: [{ view: targets.colourView, resolveTarget: surface.createView(),
      clearValue: [0.02, 0.03, 0.06, 1], loadOp: "clear", storeOp: "discard" }],
    depthStencilAttachment: { view: targets.depthView, depthClearValue: 1,
      depthLoadOp: "clear", depthStoreOp: "discard" },
  });
  pass.setPipeline(pipeline);
  pass.setBindGroup(0, bindGroup);
  pass.setVertexBuffer(0, vertexBuffer);
  pass.setIndexBuffer(indexBuffer, "uint16");
  pass.drawIndexed(mesh.indices.length, COUNT);
  pass.end();
  device.queue.submit([encoder.finish()]);
  frames++;
}

const seconds = (performance.now() - start) / 1000;
console.log(`${frames} frames of ${COUNT} cubes in ${seconds.toFixed(2)}s = ${(frames / seconds).toFixed(1)} fps`);
targets.destroy();
context.unconfigure();
window.close();
device.destroy();
