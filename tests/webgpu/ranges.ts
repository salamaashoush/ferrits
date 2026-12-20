import { gpu, GPUBufferUsage } from "ferrits:webgpu";

function refuses(what: string, run: () => void): void {
  try { run(); } catch (error) { if (error instanceof TypeError) return; throw error; }
  throw new Error(`${what} was accepted`);
}

const adapter = await gpu.requestAdapter();
if (adapter === null) throw new Error("no adapter");
const device = await adapter.requestDevice();
const buffer = device.createBuffer({ size: 256, usage: GPUBufferUsage.COPY_SRC | GPUBufferUsage.COPY_DST });
const encoder = device.createCommandEncoder();

refuses("NaN size", () => encoder.copyBufferToBuffer(buffer, 0, buffer, 128, NaN));
refuses("negative size", () => encoder.copyBufferToBuffer(buffer, 0, buffer, 128, -1));
refuses("infinite offset", () => encoder.copyBufferToBuffer(buffer, Infinity, buffer, 128, 4));
refuses("out of range usage", () => device.createBuffer({ size: 16, usage: 4294967296 }));
refuses("negative usage", () => device.createBuffer({ size: 16, usage: -1 }));
// `[EnforceRange]` truncates towards zero, so a fraction inside the range is
// the integer below it rather than an error.
const truncated = device.createBuffer({ size: 16.75, usage: GPUBufferUsage.COPY_DST });
if (truncated.size !== 16) throw new Error(`fractional size became ${truncated.size}`);
truncated.destroy();
buffer.destroy();
device.destroy();
console.log("webgpu ranges: ok");
