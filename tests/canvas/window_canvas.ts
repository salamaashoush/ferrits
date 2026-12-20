// Real on-screen WindowCanvas backed by SDL3 desktop windows + Dawn Vulkan
// swapchain for both `getContext("webgpu")` and `getContext("2d")`.

import { Window } from "ferrits:window";
import { createWindowCanvas } from "ferrits:canvas";
import { gpu } from "ferrits:webgpu";

function assert(ok: boolean, msg: string): void {
  if (!ok) throw new Error(msg);
}

async function main(): Promise<void> {
  // 1. Real on-screen WebGPU window via WindowCanvas.getContext("webgpu")
  const winGpu = new Window({ title: "WindowCanvas WebGPU", width: 320, height: 240, visible: false });
  const canvasGpu = createWindowCanvas(winGpu);
  const rect = canvasGpu.getBoundingClientRect();
  assert(rect.width === 320 && rect.height === 240, "bounding rect matches window");
  assert(canvasGpu.clientWidth === 320 && canvasGpu.clientHeight === 240, "client size matches");

  const adapter = await gpu.requestAdapter();
  assert(adapter !== null, "webgpu adapter");
  const device = await adapter!.requestDevice();
  const gctx = canvasGpu.getContext("webgpu");
  assert(gctx !== null, "webgpu context on WindowCanvas");
  assert(canvasGpu.getContext("2d") === null, "mutually exclusive context type");
  gctx!.configure({
    device,
    format: gpu.getPreferredCanvasFormat(),
    alphaMode: "opaque",
  });

  for (let i = 0; i < 3; i++) {
    const tex = gctx!.getCurrentTexture();
    const enc = device.createCommandEncoder();
    const pass = enc.beginRenderPass({
      colorAttachments: [
        {
          view: tex.createView(),
          loadOp: "clear",
          storeOp: "store",
          clearValue: { r: 0.1 * (i + 1), g: 0.3, b: 0.8, a: 1.0 },
        },
      ],
    });
    pass.end();
    device.queue.submit([enc.finish()]);
    await winGpu.nextFrame();
  }
  canvasGpu.close();
  device.destroy();

  // 2. Real on-screen Canvas 2D window via WindowCanvas.getContext("2d")
  const win2d = new Window({ title: "WindowCanvas 2D", width: 320, height: 240, visible: false });
  const canvas2d = createWindowCanvas(win2d);
  const ctx2d = canvas2d.getContext("2d");
  assert(ctx2d !== null, "2d context on WindowCanvas");
  assert(canvas2d.getContext("webgpu") === null, "mutually exclusive webgpu context");

  const onMove = (_ev: Event): void => {};
  canvas2d.addEventListener("pointermove", onMove);
  canvas2d.removeEventListener("pointermove", onMove);

  for (let i = 0; i < 3; i++) {
    const c = i === 0 ? ctx2d! : canvas2d.beginFrame();
    c.fillStyle = "#102030";
    c.fillRect(0, 0, canvas2d.width, canvas2d.height);
    c.fillStyle = "#ff8020";
    c.fillRect(20 + i * 10, 20, 80, 60);
    canvas2d.present();
    await win2d.nextFrame();
  }
  canvas2d.close();

  console.log("window canvas webgpu & 2d: ok");
}

await main();
