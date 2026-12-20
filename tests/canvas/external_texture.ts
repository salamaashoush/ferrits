// Native `GPUDevice.importExternalTexture` (VideoFrame + OffscreenCanvas) bound
// as WGSL `texture_external` on Dawn, plus HDR `OffscreenCanvas` WebGPU
// (`rgba16float`, `display-p3`, `toneMapping: { mode: "extended" }`).

import { canvasDevice } from "ferrits:canvas";
import { VideoFrame } from "ferrits:webcodecs";

function assert(ok: boolean, msg: string): void {
  if (!ok) throw new Error(msg);
}

function near(actual: number, expected: number, tol: number, label: string): void {
  if (Math.abs(actual - expected) > tol) {
    throw new Error(`${label}: expected ${expected} (±${tol}), got ${actual}`);
  }
}

async function main(): Promise<void> {
  const device = canvasDevice();

  // 1. Create a solid-color VideoFrame (RGBA: 200, 80, 40, 255)
  const w = 16;
  const h = 16;
  const pixels = new Uint8Array(w * h * 4);
  for (let i = 0; i < w * h * 4; i += 4) {
    pixels[i] = 200;
    pixels[i + 1] = 80;
    pixels[i + 2] = 40;
    pixels[i + 3] = 255;
  }
  const frame = new VideoFrame(pixels, {
    format: "RGBA",
    codedWidth: w,
    codedHeight: h,
    timestamp: 0,
  });

  // 2. Import as GPUExternalTexture directly via standard GPUDevice.importExternalTexture
  const ext = device.importExternalTexture({
    label: "video-frame-ext",
    source: frame,
    colorSpace: "srgb",
  });
  assert(ext.label === "video-frame-ext", "external texture label");
  ext.label = "video-frame-ext-renamed";
  assert(ext.label === "video-frame-ext-renamed", "external texture relabel");

  // 3. Explicit bind group layout with `externalTexture: {}` + WGSL `texture_external`
  const bgl = device.createBindGroupLayout({
    entries: [
      { binding: 0, visibility: GPUShaderStage.FRAGMENT, sampler: {} },
      { binding: 1, visibility: GPUShaderStage.FRAGMENT, externalTexture: {} },
    ],
  });
  const sampler = device.createSampler({ magFilter: "nearest", minFilter: "nearest" });
  const bg = device.createBindGroup({
    layout: bgl,
    entries: [
      { binding: 0, resource: sampler },
      { binding: 1, resource: ext },
    ],
  });

  const shader = device.createShaderModule({
    code: `
      @group(0) @binding(0) var s: sampler;
      @group(0) @binding(1) var ext: texture_external;

      @vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
        var pos = array<vec2<f32>, 3>(
          vec2<f32>(-1.0, -1.0),
          vec2<f32>( 3.0, -1.0),
          vec2<f32>(-1.0,  3.0)
        );
        return vec4<f32>(pos[i], 0.0, 1.0);
      }

      @fragment fn fs() -> @location(0) vec4<f32> {
        return textureSampleBaseClampToEdge(ext, s, vec2<f32>(0.5, 0.5));
      }
    `,
  });

  const pipeline = device.createRenderPipeline({
    layout: device.createPipelineLayout({ bindGroupLayouts: [bgl] }),
    vertex: { module: shader, entryPoint: "vs" },
    fragment: {
      module: shader,
      entryPoint: "fs",
      targets: [{ format: "rgba8unorm" }],
    },
  });

  const target = device.createTexture({
    size: [4, 4],
    format: "rgba8unorm",
    usage: GPUTextureUsage.RENDER_ATTACHMENT | GPUTextureUsage.COPY_SRC,
  });
  const staging = device.createBuffer({
    size: 256 * 4,
    usage: GPUBufferUsage.COPY_DST | GPUBufferUsage.MAP_READ,
  });

  const enc = device.createCommandEncoder();
  const pass = enc.beginRenderPass({
    colorAttachments: [
      {
        view: target.createView(),
        loadOp: "clear",
        storeOp: "store",
        clearValue: { r: 0, g: 0, b: 0, a: 0 },
      },
    ],
  });
  pass.setPipeline(pipeline);
  pass.setBindGroup(0, bg);
  pass.draw(3);
  pass.end();
  enc.copyTextureToBuffer({ texture: target }, { buffer: staging, bytesPerRow: 256 }, [4, 4]);
  device.queue.submit([enc.finish()]);

  await staging.mapAsync(GPUMapMode.READ);
  const out = new Uint8Array(staging.getMappedRange());
  near(out[0]!, 200, 2, "ext video R");
  near(out[1]!, 80, 2, "ext video G");
  near(out[2]!, 40, 2, "ext video B");
  near(out[3]!, 255, 1, "ext video A");
  staging.unmap();
  staging.destroy();
  target.destroy();
  frame.close();

  // 4. HDR OffscreenCanvas WebGPU context (`rgba16float` + `display-p3` + `extended`)
  //    composited into a `float16` `display-p3` 2D OffscreenCanvas via `drawImage`
  const gpuCanvas = new OffscreenCanvas(8, 8);
  const gctx = gpuCanvas.getContext("webgpu");
  assert(gctx !== null, "offscreen webgpu context");
  gctx!.configure({
    device,
    format: "rgba16float",
    colorSpace: "display-p3",
    toneMapping: { mode: "extended" },
    alphaMode: "premultiplied",
  });
  const cfg = gctx!.getConfiguration();
  assert(cfg !== null, "webgpu config");
  assert(cfg!.format === "rgba16float", "hdr format");
  assert(cfg!.colorSpace === "display-p3", "hdr colorSpace");
  assert(cfg!.toneMapping?.mode === "extended", "hdr toneMapping");

  const enc2 = device.createCommandEncoder();
  const pass2 = enc2.beginRenderPass({
    colorAttachments: [
      {
        view: gctx!.getCurrentTexture().createView(),
        loadOp: "clear",
        storeOp: "store",
        clearValue: { r: 1.5, g: 0.25, b: 0.1, a: 1.0 },
      },
    ],
  });
  pass2.end();
  device.queue.submit([enc2.finish()]);

  // Also test importing an OffscreenCanvas as GPUExternalTexture in display-p3
  const extCanvas = device.importExternalTexture({
    source: gpuCanvas,
    colorSpace: "display-p3",
  });
  assert(extCanvas !== null, "offscreen external texture");

  // Composite HDR WebGPU OffscreenCanvas into HDR 2D OffscreenCanvas
  const dst2d = new OffscreenCanvas(8, 8);
  const ctx2d = dst2d.getContext("2d", { colorSpace: "display-p3", colorType: "float16" })!;
  ctx2d.drawImage(gpuCanvas, 0, 0);
  const img = ctx2d.getImageData(4, 4, 1, 1, { colorSpace: "display-p3", pixelFormat: "rgba-float16" });
  near(img.data[0]!, 1.5, 0.02, "hdr webgpu->2d R");
  near(img.data[1]!, 0.25, 0.02, "hdr webgpu->2d G");
  near(img.data[2]!, 0.1, 0.02, "hdr webgpu->2d B");
  near(img.data[3]!, 1.0, 0.02, "hdr webgpu->2d A");

  console.log("webgpu external texture & hdr offscreen: ok");
}

await main();
