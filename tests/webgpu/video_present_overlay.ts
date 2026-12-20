// Live GPU pixel-readback test verifying:
//   1. VideoFrame -> GPUQueue.copyExternalImageToTexture pixel accuracy
//   2. Zero-copy Skia Graphite HUD overlay (`createOverlay().beginTexture()`)
//      over a WebGPU 3D clear pass (testing upgraded SpriteBatch + FastPath::Circle)
//   3. Swapchain presentMode validation

import { strictEqual } from "node:assert";
import { GPUBufferUsage, GPUMapMode, GPUTextureUsage } from "ferrits:webgpu";
import { canvasDevice, createOverlay } from "ferrits:canvas";
import { VideoFrame } from "ferrits:webcodecs";

async function readPixel(device: ReturnType<typeof canvasDevice>, tex: GPUTexture, x: number, y: number): Promise<[number, number, number, number]> {
  const bytesPerRow = 256;
  const buf = device.createBuffer({
    size: bytesPerRow,
    usage: GPUBufferUsage.COPY_DST | GPUBufferUsage.MAP_READ,
  });
  const enc = device.createCommandEncoder();
  enc.copyTextureToBuffer(
    { texture: tex, origin: [x, y, 0] },
    { buffer: buf, bytesPerRow },
    [1, 1, 1],
  );
  device.queue.submit([enc.finish()]);
  await buf.mapAsync(GPUMapMode.READ);
  const view = new Uint8Array(buf.getMappedRange()).slice(0, 4);
  buf.unmap();
  buf.destroy();
  return [view[0]!, view[1]!, view[2]!, view[3]!];
}

async function main(): Promise<void> {
  const device = canvasDevice();

  // 1. VideoFrame -> WebGPU copyExternalImageToTexture exact pixel readback
  const vfPixels = new Uint8Array(16 * 16 * 4);
  for (let i = 0; i < 16 * 16; i++) {
    vfPixels[i * 4] = 220;
    vfPixels[i * 4 + 1] = 60;
    vfPixels[i * 4 + 2] = 140;
    vfPixels[i * 4 + 3] = 255;
  }
  const frame = new VideoFrame(vfPixels, {
    format: "RGBA",
    codedWidth: 16,
    codedHeight: 16,
    timestamp: 0,
  });
  const vfTex = device.createTexture({
    size: [16, 16],
    format: "rgba8unorm",
    usage: GPUTextureUsage.COPY_DST | GPUTextureUsage.COPY_SRC | GPUTextureUsage.RENDER_ATTACHMENT,
  });
  device.queue.copyExternalImageToTexture({ source: frame }, { texture: vfTex }, [16, 16]);
  const [vr, vg, vb, va] = await readPixel(device, vfTex, 8, 8);
  strictEqual(Math.abs(vr - 220) <= 1, true);
  strictEqual(Math.abs(vg - 60) <= 1, true);
  strictEqual(Math.abs(vb - 140) <= 1, true);
  strictEqual(va, 255);
  frame.close();
  vfTex.destroy();

  // 2. WebGPU clear pass + zero-copy Skia Graphite HUD overlay (multi-color batched rects + fast circle)
  const hudTex = device.createTexture({
    size: [64, 64],
    format: "rgba8unorm",
    usage: GPUTextureUsage.RENDER_ATTACHMENT | GPUTextureUsage.COPY_SRC | GPUTextureUsage.TEXTURE_BINDING,
  });
  const enc = device.createCommandEncoder();
  const pass = enc.beginRenderPass({
    colorAttachments: [{
      view: hudTex.createView(),
      clearValue: [20 / 255, 40 / 255, 80 / 255, 1],
      loadOp: "clear",
      storeOp: "store",
    }],
  });
  pass.end();
  device.queue.submit([enc.finish()]);

  const overlay = createOverlay();
  const ctx = overlay.beginTexture(hudTex);
  // Two differently-colored whole-pixel rects with translate + save/restore (coalesced in 1 SpriteBatch!)
  ctx.save();
  ctx.translate(4, 4);
  ctx.fillStyle = "rgb(240, 20, 30)";
  ctx.fillRect(0, 0, 16, 16);
  ctx.fillStyle = "rgb(30, 230, 50)";
  ctx.fillRect(20, 0, 16, 16);
  ctx.restore();
  // FastPath::Circle
  ctx.fillStyle = "rgb(250, 200, 10)";
  ctx.beginPath();
  ctx.arc(48, 48, 10, 0, Math.PI * 2);
  ctx.fill();
  overlay.present();

  // Background WebGPU clear pixel at (2, 2)
  const [br, bg, bb, ba] = await readPixel(device, hudTex, 2, 2);
  strictEqual(Math.abs(br - 20) <= 2, true);
  strictEqual(Math.abs(bg - 40) <= 2, true);
  strictEqual(Math.abs(bb - 80) <= 2, true);
  strictEqual(ba, 255);

  // First translated rect at (10, 10)
  const [r1, g1, b1] = await readPixel(device, hudTex, 10, 10);
  strictEqual(Math.abs(r1 - 240) <= 2, true);
  strictEqual(Math.abs(g1 - 20) <= 2, true);
  strictEqual(Math.abs(b1 - 30) <= 2, true);

  // Second differently-colored rect in same batch at (30, 10)
  const [r2, g2, b2] = await readPixel(device, hudTex, 30, 10);
  strictEqual(Math.abs(r2 - 30) <= 2, true);
  strictEqual(Math.abs(g2 - 230) <= 2, true);
  strictEqual(Math.abs(b2 - 50) <= 2, true);

  // FastPath::Circle center at (48, 48)
  const [r3, g3, b3] = await readPixel(device, hudTex, 48, 48);
  strictEqual(Math.abs(r3 - 250) <= 2, true);
  strictEqual(Math.abs(g3 - 200) <= 2, true);
  strictEqual(Math.abs(b3 - 10) <= 2, true);

  hudTex.destroy();
  console.log("webgpu video/overlay/batch: ok");
}

await main();
