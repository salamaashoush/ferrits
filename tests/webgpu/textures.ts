import { gpu, GPUBufferUsage, GPUMapMode, GPUTextureUsage, GPUValidationError } from "ferrits:webgpu";

function check(value: boolean, message: string): void {
  if (!value) throw new Error(message);
}

async function main(): Promise<void> {
  const adapter = await gpu.requestAdapter();
  if (adapter === null) throw new Error("WebGPU adapter required");
  const device = await adapter.requestDevice();
  device.pushErrorScope("validation");
  const texture = device.createTexture({ label: "Salama texture", size: [4, 3, 2], format: "rgba8unorm",
    usage: GPUTextureUsage.COPY_SRC | GPUTextureUsage.COPY_DST | GPUTextureUsage.TEXTURE_BINDING,
    viewFormats: ["rgba8unorm-srgb"] });
  check(texture.width === 4 && texture.height === 3 && texture.depthOrArrayLayers === 2, "texture extent");
  check(texture.format === "rgba8unorm" && texture.dimension === "2d" && texture.mipLevelCount === 1 && texture.sampleCount === 1, "texture properties");
  const view = texture.createView({ label: "layer", format: "rgba8unorm-srgb", dimension: "2d", baseArrayLayer: 1, arrayLayerCount: 1 });
  check(view.label === "layer", "view label");
  const sampler = device.createSampler({ label: "filtered", magFilter: "linear", minFilter: "linear", mipmapFilter: "linear", maxAnisotropy: 2.5 });
  check(sampler.label === "filtered", "sampler label");
  const source = new Uint8Array(112);
  for (let i = 0; i < 96; i++) source[i + 8] = i * 7 % 256;
  device.queue.writeTexture({ texture }, source.subarray(8, 104), { bytesPerRow: 16, rowsPerImage: 3 }, { width: 4, height: 3, depthOrArrayLayers: 2 });
  const peer = device.createTexture({ size: { width: 4, height: 3, depthOrArrayLayers: 2 }, format: "rgba8unorm",
    usage: GPUTextureUsage.COPY_SRC | GPUTextureUsage.COPY_DST });
  const readback = device.createBuffer({ size: 1536, usage: GPUBufferUsage.COPY_DST | GPUBufferUsage.MAP_READ });
  const encoder = device.createCommandEncoder();
  encoder.copyTextureToTexture({ texture }, { texture: peer }, [4, 3, 2]);
  encoder.copyTextureToBuffer({ texture: peer }, { buffer: readback, bytesPerRow: 256, rowsPerImage: 3 }, [4, 3, 2]);
  device.queue.submit([encoder.finish()]);
  check(await device.popErrorScope() === null, "valid textures and copies");
  await readback.mapAsync(GPUMapMode.READ);
  const output = new Uint8Array(readback.getMappedRange());
  for (let row = 0; row < 6; row++) for (let byte = 0; byte < 16; byte++)
    check(output[row * 256 + byte] === source[8 + row * 16 + byte], "texture pixel readback");
  readback.unmap();
  const upload = device.createBuffer({ size: 1536, usage: GPUBufferUsage.COPY_SRC, mappedAtCreation: true });
  const uploadBytes = new Uint8Array(upload.getMappedRange());
  for (let row = 0; row < 6; row++) for (let byte = 0; byte < 16; byte++) uploadBytes[row * 256 + byte] = 255 - source[8 + row * 16 + byte]!;
  upload.unmap();
  const copy = device.createCommandEncoder();
  copy.copyBufferToTexture({ buffer: upload, bytesPerRow: 256, rowsPerImage: 3 }, { texture: peer }, [4, 3, 2]);
  copy.copyTextureToBuffer({ texture: peer }, { buffer: readback, bytesPerRow: 256, rowsPerImage: 3 }, [4, 3, 2]);
  device.queue.submit([copy.finish()]);
  await readback.mapAsync(GPUMapMode.READ);
  const second = new Uint8Array(readback.getMappedRange());
  for (let row = 0; row < 6; row++) for (let byte = 0; byte < 16; byte++)
    check(second[row * 256 + byte] === 255 - source[8 + row * 16 + byte]!, "buffer texture copy");
  readback.unmap();
  device.pushErrorScope("validation");
  texture.createView({ mipLevelCount: 4294967295 });
  check(await device.popErrorScope() instanceof GPUValidationError, "explicit maximum mip count is not omission");
  let badFloat = false;
  try { device.createSampler({ lodMaxClamp: Infinity }); } catch (error) { badFloat = error instanceof TypeError; }
  check(badFloat, "sampler finite float conversion");
  texture.destroy(); peer.destroy(); readback.destroy(); upload.destroy(); device.destroy();
  console.log("webgpu textures: ok");
}

await main();
