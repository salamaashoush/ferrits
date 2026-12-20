import { gpu, GPUTextureUsage, GPUBufferUsage, GPUMapMode, GPUValidationError } from "ferrits:webgpu";

function check(value: boolean, message: string): void {
  if (!value) throw new Error(message);
}

async function main(): Promise<void> {
  const adapter = await gpu.requestAdapter();
  if (adapter === null) throw new Error("WebGPU adapter required");
  const device = await adapter.requestDevice();
  device.pushErrorScope("validation");
  const shader = device.createShaderModule({ code: `
    @vertex fn vertex(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
      let positions = array(vec2f(-1.0,-1.0), vec2f(3.0,-1.0), vec2f(-1.0,3.0));
      return vec4f(positions[i], 0.0, 1.0);
    }
    @fragment fn fragment() -> @location(0) vec4f { return vec4f(0.0,1.0,0.0,1.0); }
  ` });
  const pipeline = device.createRenderPipeline({ label: "Salama render", layout: "auto",
    vertex: { module: shader }, fragment: { module: shader, targets: [{ format: "rgba8unorm" }] } });
  check(pipeline.label === "Salama render", "render pipeline label");
  const texture = device.createTexture({ size: [4, 4], format: "rgba8unorm", usage: GPUTextureUsage.RENDER_ATTACHMENT | GPUTextureUsage.COPY_SRC });
  const readback = device.createBuffer({ size: 1280, usage: GPUBufferUsage.COPY_DST | GPUBufferUsage.MAP_READ });
  const query = device.createQuerySet({ type: "occlusion", count: 1 });
  check(query.type === "occlusion" && query.count === 1, "query properties");
  const queryResult = device.createBuffer({ size: 8, usage: GPUBufferUsage.QUERY_RESOLVE | GPUBufferUsage.COPY_SRC });
  const encoder = device.createCommandEncoder();
  encoder.pushDebugGroup("frame");
  const pass = encoder.beginRenderPass({ colorAttachments: [{ view: texture, clearValue: [1, 0, 0, 1], loadOp: "clear", storeOp: "store" }], occlusionQuerySet: query });
  pass.setPipeline(pipeline);
  pass.setViewport(0, 0, 4, 4, 0, 1);
  pass.setScissorRect(0, 0, 4, 4);
  pass.setBlendConstant({ r: 0, g: 0, b: 0, a: 1 });
  pass.setStencilReference(0);
  pass.pushDebugGroup("triangle");
  pass.beginOcclusionQuery(0);
  pass.draw(3);
  pass.endOcclusionQuery();
  pass.insertDebugMarker("drawn");
  pass.popDebugGroup();
  pass.end();
  encoder.copyTextureToBuffer({ texture }, { buffer: readback, bytesPerRow: 256 }, [4, 4]);
  encoder.resolveQuerySet(query, 0, 1, queryResult, 0);
  encoder.copyBufferToBuffer(queryResult, 0, readback, 1024, 8);
  encoder.popDebugGroup();
  device.queue.submit([encoder.finish()]);
  const firstError = await device.popErrorScope();
  if (firstError !== null) throw new Error(firstError.message);
  await readback.mapAsync(GPUMapMode.READ);
  const mapping = readback.getMappedRange();
  const pixels = new Uint8Array(mapping);
  for (let y = 0; y < 4; y++) for (let x = 0; x < 4; x++) {
    const at = y * 256 + x * 4;
    check(pixels[at] === 0 && pixels[at + 1] === 255 && pixels[at + 2] === 0 && pixels[at + 3] === 255, "rendered green pixel");
  }
  check(new DataView(mapping).getBigUint64(1024, true) > 0n, "occlusion query resolved");
  readback.unmap();

  device.pushErrorScope("validation");
  const bundleEncoder = device.createRenderBundleEncoder({ colorFormats: ["rgba8unorm"] });
  bundleEncoder.pushDebugGroup("bundle");
  bundleEncoder.setPipeline(pipeline);
  bundleEncoder.draw(3);
  bundleEncoder.popDebugGroup();
  const bundle = bundleEncoder.finish({ label: "triangle bundle" });
  check(bundle.label === "triangle bundle", "bundle label");
  const bundled = device.createCommandEncoder();
  const bundledPass = bundled.beginRenderPass({ colorAttachments: [{ view: texture.createView(), loadOp: "clear", storeOp: "store" }] });
  bundledPass.executeBundles([bundle]);
  bundledPass.end();
  bundled.copyTextureToBuffer({ texture }, { buffer: readback, bytesPerRow: 256 }, [4, 4]);
  device.queue.submit([bundled.finish()]);
  check(await device.popErrorScope() === null, "render bundle validation");
  await readback.mapAsync(GPUMapMode.READ);
  const bundlePixels = new Uint8Array(readback.getMappedRange());
  check(bundlePixels[1] === 255 && bundlePixels[3] === 255, "bundle rendered");
  readback.unmap();

  device.pushErrorScope("validation");
  const invalid = device.createCommandEncoder();
  const invalidPass = invalid.beginRenderPass({ colorAttachments: [{ view: texture, loadOp: "clear", storeOp: "store" }], maxDrawCount: 0 });
  invalidPass.setPipeline(pipeline); invalidPass.draw(3); invalidPass.end(); invalid.finish();
  check(await device.popErrorScope() instanceof GPUValidationError, "max draw count validation");
  texture.destroy(); readback.destroy(); queryResult.destroy(); query.destroy(); device.destroy();
  console.log("webgpu render: ok");
}

await main();
