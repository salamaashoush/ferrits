import { Window } from "ferrits:window";
import { gpu, GPUTextureUsage } from "ferrits:webgpu";

function check(value: boolean, message: string): void {
  if (!value) throw new Error(message);
}

async function main(): Promise<void> {
  const adapter = await gpu.requestAdapter();
  if (adapter === null) throw new Error("WebGPU adapter required");
  const device = await adapter.requestDevice();
  const window = new Window({ width: 320, height: 240, title: "salama webgpu surface" });
  const timeout = setTimeout(() => window.close(), 20000);
  try {
    const context = gpu.getContext(window);
    check(context.canvas === window, "the context reports the window it presents to");
    check(context.getConfiguration() === null, "an unconfigured context has no configuration");

    const format = gpu.getPreferredCanvasFormat();
    context.configure({ device, format, alphaMode: "opaque" });
    const configuration = context.getConfiguration();
    check(configuration !== null, "a configured context answers its configuration");
    check(configuration!.format === format, "the configuration keeps its format");
    check(configuration!.usage === GPUTextureUsage.RENDER_ATTACHMENT, "the default usage is a render attachment");
    check(configuration!.alphaMode === "opaque", "the configuration keeps its alpha mode");
    check(configuration!.device === device, "the configuration keeps its device");

    device.pushErrorScope("validation");
    let previous: unknown = null;
    for (let frame = 0; frame < 8; frame++) {
      await window.nextFrame();
      const texture = context.getCurrentTexture();
      check(context.getCurrentTexture() === texture, "one texture for one frame");
      check(texture !== previous, "a presented frame is followed by a new texture");
      check(texture.width === window.pixelWidth && texture.height === window.pixelHeight,
        "the surface texture is the window's pixel size");
      check(texture.format === format, "the surface texture takes the configured format");
      check((texture.usage & GPUTextureUsage.RENDER_ATTACHMENT) !== 0, "the surface texture is an attachment");
      previous = texture;
      const encoder = device.createCommandEncoder();
      const pass = encoder.beginRenderPass({ colorAttachments: [{ view: texture.createView(),
        clearValue: [frame / 8, 0.25, 0.5, 1], loadOp: "clear", storeOp: "store" }] });
      pass.end();
      device.queue.submit([encoder.finish()]);
    }
    check(await device.popErrorScope() === null, "presenting eight frames raises nothing");

    window.resize(200, 160);
    await window.nextFrame();
    const resized = context.getCurrentTexture();
    check(resized.width === window.pixelWidth && resized.height === window.pixelHeight,
      "the surface follows the window size");

    context.unconfigure();
    check(context.getConfiguration() === null, "unconfigure forgets the configuration");
    let refused = false;
    try { context.getCurrentTexture(); } catch (error) { refused = error instanceof DOMException; }
    check(refused, "an unconfigured context has no current texture");

    context.configure({ device, format, alphaMode: "opaque", presentMode: "fifo" });
    await window.nextFrame();
    check(context.getCurrentTexture().width === window.pixelWidth, "a context configures again with presentMode fifo");

    let badPresentMode = false;
    try {
      const invalidMode = JSON.parse('"bogus"') as "fifo";
      context.configure({ device, format, presentMode: invalidMode });
    } catch (error) {
      badPresentMode = error instanceof TypeError;
    }
    check(badPresentMode, "invalid presentMode throws TypeError");
    context.unconfigure();
  } finally {
    clearTimeout(timeout);
    window.close();
  }
  device.destroy();
  console.log("webgpu surface: ok");
}

await main();
