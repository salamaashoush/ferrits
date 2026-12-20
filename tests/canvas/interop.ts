// WebGPU and the 2D context on one device and across two: a texture rendered
// with WebGPU drawn by a 2D context, and 2D images copied into textures with
// `copyExternalImageToTexture`. No window. Every check reads pixels back,
// from the canvas or from the texture.

import { OffscreenCanvas, ImageData, createImageBitmap, canvasDevice,
  type OffscreenCanvasRenderingContext2D } from "ferrits:canvas";
import { gpu, GPUBufferUsage, GPUMapMode, GPUTextureUsage, type GPUDevice,
  type GPUTexture, type GPUTextureFormat } from "ferrits:webgpu";

function check(value: boolean, message: string): void {
  if (!value) throw new Error(message);
}

function pixel(ctx: OffscreenCanvasRenderingContext2D, x: number, y: number): string {
  const d = ctx.getImageData(x, y, 1, 1).data;
  return d[0] + "," + d[1] + "," + d[2] + "," + d[3];
}

/// One texel's bytes, read back through a buffer.
async function texel(device: GPUDevice, texture: GPUTexture, x: number, y: number,
    bytes: number): Promise<Uint8Array> {
  const buffer = device.createBuffer({ size: 256, usage: GPUBufferUsage.COPY_DST | GPUBufferUsage.MAP_READ });
  const encoder = device.createCommandEncoder();
  encoder.copyTextureToBuffer({ texture, origin: { x, y } }, { buffer, bytesPerRow: 256 }, [1, 1, 1]);
  device.queue.submit([encoder.finish()]);
  await buffer.mapAsync(GPUMapMode.READ);
  const out = new Uint8Array(buffer.getMappedRange(0, 256)).slice(0, bytes);
  buffer.unmap();
  buffer.destroy();
  return out;
}

function text(bytes: Uint8Array): string {
  const out: number[] = [];
  for (let i = 0; i < bytes.length; i++) out.push(bytes[i]!);
  return out.join(",");
}

const adapter = await gpu.requestAdapter();
if (adapter === null) throw new Error("no adapter");
const own = await adapter.requestDevice({ label: "salama's own" });
const devices: [string, GPUDevice][] = [["the canvas's device", canvasDevice()], ["another device", own]];

for (const [name, device] of devices) {
  // A texture WebGPU cleared to red, drawn by a 2D context.
  const scene = new OffscreenCanvas(16, 16);
  const gpuContext = scene.getContext("webgpu");
  if (gpuContext === null) throw new Error("no webgpu context");
  check(scene.getContext("2d") === null, "one kind of context a canvas");
  check(gpuContext.canvas === scene && scene.getContext("webgpu") === gpuContext,
    "the context is the canvas's, and the same one each time");
  gpuContext.configure({ device, format: "rgba8unorm", alphaMode: "premultiplied" });
  const encoder = device.createCommandEncoder();
  const pass = encoder.beginRenderPass({ colorAttachments: [{
    view: gpuContext.getCurrentTexture().createView(), loadOp: "clear", storeOp: "store",
    clearValue: { r: 1, g: 0, b: 0, a: 1 },
  }] });
  pass.end();
  device.queue.submit([encoder.finish()]);
  const flat = new OffscreenCanvas(16, 16).getContext("2d");
  if (flat === null) throw new Error("no 2d context");
  flat.drawImage(scene, 0, 0);
  check(pixel(flat, 4, 4) === "255,0,0,255", name + ": a WebGPU canvas draws " + pixel(flat, 4, 4));

  // Taken as a bitmap, it leaves a new texture behind.
  const first = gpuContext.getCurrentTexture();
  const bitmap = scene.transferToImageBitmap();
  check(gpuContext.getCurrentTexture() !== first, name + ": transfer takes the texture");
  flat.clearRect(0, 0, 16, 16);
  flat.drawImage(bitmap, 0, 0);
  check(pixel(flat, 8, 8) === "255,0,0,255", name + ": the bitmap keeps what was drawn");

  // 2D pixels into textures of several formats, by both roads.
  const source = new OffscreenCanvas(8, 8).getContext("2d");
  if (source === null) throw new Error("no 2d context");
  source.fillStyle = "rgba(0, 0, 255, 0.5)";
  source.fillRect(0, 0, 8, 4);
  source.fillStyle = "#00ff00";
  source.fillRect(0, 4, 8, 4);
  const formats: [GPUTextureFormat, number][] = [["rgba8unorm", 4], ["bgra8unorm", 4], ["r16float", 2]];
  for (const [format, bytes] of formats) {
    const texture = device.createTexture({ size: [8, 8], format,
      usage: GPUTextureUsage.RENDER_ATTACHMENT | GPUTextureUsage.COPY_DST | GPUTextureUsage.COPY_SRC });
    device.queue.copyExternalImageToTexture({ source: source.canvas, flipY: true },
      { texture, premultipliedAlpha: false }, [8, 8]);
    const top = await texel(device, texture, 1, 1, bytes);
    const bottom = await texel(device, texture, 1, 6, bytes);
    if (format === "rgba8unorm") {
      check(text(top) === "0,255,0,255", name + ": flipped, green on top: " + text(top));
      check(text(bottom) === "0,0,255,128", name + ": unpremultiplied blue below: " + text(bottom));
    } else if (format === "bgra8unorm") {
      check(text(bottom) === "255,0,0,128", name + ": bgra swaps the channels: " + text(bottom));
    } else {
      const red = new Float16Array(top.buffer, top.byteOffset, 1)[0]!;
      check(red === 0, name + ": r16float keeps the red channel: " + red);
    }
  }

  // ImageData and a decoded bitmap are sources as well.
  const data = new ImageData(2, 2);
  data.data[0] = 10; data.data[1] = 20; data.data[2] = 30; data.data[3] = 255;
  const small = device.createTexture({ size: [2, 2], format: "rgba8unorm",
    usage: GPUTextureUsage.RENDER_ATTACHMENT | GPUTextureUsage.COPY_DST | GPUTextureUsage.COPY_SRC });
  device.queue.copyExternalImageToTexture({ source: data }, { texture: small }, [2, 2]);
  check(text(await texel(device, small, 0, 0, 4)) === "10,20,30,255", name + ": ImageData copies");
  const decoded = await createImageBitmap(await source.canvas.convertToBlob());
  device.queue.copyExternalImageToTexture({ source: decoded, origin: [0, 4] }, { texture: small }, [2, 2]);
  check(text(await texel(device, small, 0, 0, 4)) === "0,255,0,255", name + ": a bitmap copies from an origin");

  // The standard's two kinds of refusal: a throw for the source, a
  // validation error for the destination.
  let thrown = "";
  try {
    device.queue.copyExternalImageToTexture({ source: data, origin: [1, 1] }, { texture: small }, [2, 2]);
  } catch (e) { thrown = (e as Error).message; }
  check(thrown.startsWith("OperationError"), name + ": outside the source throws: " + thrown);
  const readOnly = device.createTexture({ size: [2, 2], format: "rgba8unorm", usage: GPUTextureUsage.COPY_DST });
  device.pushErrorScope("validation");
  device.queue.copyExternalImageToTexture({ source: data }, { texture: readOnly }, [2, 2]);
  check(await device.popErrorScope() !== null, name + ": a destination with no render usage is a validation error");
}

console.log("canvas interop: ok");
