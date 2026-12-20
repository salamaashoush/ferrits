import { gpu, GPUBufferUsage, GPUMapMode } from "ferrits:webgpu";

function check(value: boolean, message: string): void {
  if (!value) throw new Error(message);
}

async function main(): Promise<void> {
  const adapter = await gpu.requestAdapter();
  if (adapter === null) throw new Error("WebGPU adapter required");
  if (!adapter.features.has("timestamp-query")) {
    console.log("webgpu timestamps: unavailable");
    return;
  }
  const device = await adapter.requestDevice({ requiredFeatures: ["timestamp-query"] });
  check(device.features.has("timestamp-query"), "the device carries the feature it asked for");

  const queries = device.createQuerySet({ label: "salama timestamps", type: "timestamp", count: 4 });
  check(queries.type === "timestamp" && queries.count === 4, "the query set describes itself");
  const resolved = device.createBuffer({ size: 32,
    usage: GPUBufferUsage.QUERY_RESOLVE | GPUBufferUsage.COPY_SRC });
  const readback = device.createBuffer({ size: 32, usage: GPUBufferUsage.COPY_DST | GPUBufferUsage.MAP_READ });

  const shader = device.createShaderModule({ code: `
    @group(0) @binding(0) var<storage, read_write> values: array<u32, 64>;
    @compute @workgroup_size(64) fn main(@builtin(global_invocation_id) id: vec3u) {
      var total = 0u;
      for (var i = 0u; i < 512u; i = i + 1u) { total = total + i * id.x; }
      values[id.x] = total;
    }
  ` });
  const pipeline = device.createComputePipeline({ layout: "auto", compute: { module: shader } });
  const storage = device.createBuffer({ size: 256, usage: GPUBufferUsage.STORAGE });
  const group = device.createBindGroup({ layout: pipeline.getBindGroupLayout(0),
    entries: [{ binding: 0, resource: { buffer: storage } }] });

  device.pushErrorScope("validation");
  const encoder = device.createCommandEncoder();
  const pass = encoder.beginComputePass({ label: "timed",
    timestampWrites: { querySet: queries, beginningOfPassWriteIndex: 0, endOfPassWriteIndex: 1 } });
  pass.setPipeline(pipeline);
  pass.setBindGroup(0, group);
  pass.dispatchWorkgroups(1);
  pass.end();
  encoder.resolveQuerySet(queries, 0, 2, resolved, 0);
  encoder.copyBufferToBuffer(resolved, 0, readback, 0, 16);
  device.queue.submit([encoder.finish()]);
  check(await device.popErrorScope() === null, "a timed compute pass is valid");
  await device.queue.onSubmittedWorkDone();

  await readback.mapAsync(GPUMapMode.READ);
  const times = new BigUint64Array(readback.getMappedRange(0, 16));
  // Nanoseconds on the device's own clock, quantised: Dawn rounds a
  // timestamp to a hundred microseconds unless a build turns that off, so a
  // pass shorter than the quantum reads as having taken no time at all. What
  // is checked is that both were written and that time did not run backwards.
  check(times[0]! > 0n, "the pass wrote a beginning timestamp");
  check(times[1]! >= times[0]!, "the end of the pass is not before its beginning");
  readback.unmap();

  // An index past the end of the set is the error the standard names.
  device.pushErrorScope("validation");
  const invalid = device.createCommandEncoder();
  const invalidPass = invalid.beginComputePass({
    timestampWrites: { querySet: queries, beginningOfPassWriteIndex: 9 } });
  invalidPass.end();
  invalid.finish();
  check(await device.popErrorScope() !== null, "a timestamp index past the end is refused");

  queries.destroy();
  storage.destroy();
  resolved.destroy();
  readback.destroy();
  device.destroy();
  console.log("webgpu timestamps: ok");
}

await main();
