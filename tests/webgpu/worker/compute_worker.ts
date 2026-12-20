// Worker-thread WebGPU compute pass + readback running on a dedicated pthread.
import { parentPort } from "node:worker_threads";
import { GPUBufferUsage, GPUMapMode } from "ferrits:webgpu";

async function run(): Promise<void> {
  const adapter = await navigator.gpu.requestAdapter();
  if (adapter === null) {
    parentPort?.postMessage(-1);
    return;
  }
  const device = await adapter.requestDevice();
  const shader = device.createShaderModule({
    code: `
      @group(0) @binding(0) var<storage, read_write> data: array<u32>;
      @compute @workgroup_size(4)
      fn main(@builtin(global_invocation_id) id: vec3u) {
        let i = id.x;
        data[i] = (i + 1u) * 10u;
      }
    `,
  });
  const pipeline = device.createComputePipeline({
    layout: "auto",
    compute: { module: shader, entryPoint: "main" },
  });
  const storage = device.createBuffer({
    size: 16,
    usage: GPUBufferUsage.STORAGE | GPUBufferUsage.COPY_SRC,
  });
  const readback = device.createBuffer({
    size: 16,
    usage: GPUBufferUsage.COPY_DST | GPUBufferUsage.MAP_READ,
  });
  const bindGroup = device.createBindGroup({
    layout: pipeline.getBindGroupLayout(0),
    entries: [{ binding: 0, resource: { buffer: storage } }],
  });
  const enc = device.createCommandEncoder();
  const pass = enc.beginComputePass();
  pass.setPipeline(pipeline);
  pass.setBindGroup(0, bindGroup);
  pass.dispatchWorkgroups(1);
  pass.end();
  enc.copyBufferToBuffer(storage, 0, readback, 0, 16);
  device.queue.submit([enc.finish()]);
  await readback.mapAsync(GPUMapMode.READ);
  const out = new Uint32Array(readback.getMappedRange());
  const sum = out[0]! + out[1]! + out[2]! + out[3]!;
  readback.unmap();
  readback.destroy();
  storage.destroy();
  device.destroy();
  parentPort?.postMessage(sum);
}

await run();
