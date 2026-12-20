import { gpu, GPUPipelineError } from "ferrits:webgpu";

function check(value: boolean, message: string): void {
  if (!value) throw new Error(message);
}

async function main(): Promise<void> {
  // The export and the global are one object rather than two that agree:
  // every surface a device presents to has to come from the instance its
  // adapter came from, so two would be a program that cannot present.
  check(navigator.gpu === gpu, "the global and the export are the same GPU");

  const adapter = await gpu.requestAdapter();
  if (adapter === null) throw new Error("WebGPU adapter required");

  check(adapter.features.has("core-features-and-limits"), "core adapter features");
  check(adapter.features.size >= 1, "adapter feature count");
  let iterated = 0;
  for (const feature of adapter.features) {
    check(adapter.features.has(feature), "iterated feature is a member");
    iterated++;
  }
  check(iterated === adapter.features.size, "iteration covers the set");
  let visited = 0;
  adapter.features.forEach((value, key, parent) => {
    check(value === key && parent.has(value), "forEach passes the value twice and the set");
    visited++;
  });
  check(visited === adapter.features.size, "forEach covers the set");
  for (const [value, key] of adapter.features.entries()) check(value === key, "entries pair a value with itself");
  check(adapter.features.keys().next().value === adapter.features.values().next().value, "keys and values agree");

  check(adapter.limits.maxTextureDimension2D >= 8192, "core maxTextureDimension2D");
  check(adapter.limits.maxBindGroups >= 4, "core maxBindGroups");
  check(adapter.limits.maxBufferSize >= 268435456, "core maxBufferSize");
  check(adapter.limits.minUniformBufferOffsetAlignment >= 32, "uniform offset alignment");
  check(adapter.limits.maxComputeWorkgroupSizeX >= 256, "core workgroup width");
  check(adapter.info.subgroupMinSize >= 1 && adapter.info.subgroupMaxSize >= adapter.info.subgroupMinSize,
    "subgroup size range");

  const format = gpu.getPreferredCanvasFormat();
  check(format === "bgra8unorm" || format === "rgba8unorm", "preferred canvas format");
  check(gpu.wgslLanguageFeatures === gpu.wgslLanguageFeatures, "one WGSL feature set");

  const device = await adapter.requestDevice({
    requiredLimits: { maxTextureDimension2D: adapter.limits.maxTextureDimension2D },
  });
  check(device.features.has("core-features-and-limits"), "core device features");
  check(device.limits.maxTextureDimension2D === adapter.limits.maxTextureDimension2D, "a requested limit is granted");
  // Every limit the descriptor did not ask for is the specification's default,
  // which is not what the adapter supports.
  check(device.limits.maxBindGroups === 4, "an unrequested limit is the default");
  check(device.adapterInfo === adapter.info, "the device reports its adapter's info");

  // One device to an adapter: the second request is refused rather than served.
  let consumed: unknown = null;
  try { await adapter.requestDevice(); } catch (error) { consumed = error; }
  check(consumed instanceof DOMException, "a consumed adapter refuses a second device");
  check((consumed as DOMException).name === "OperationError", "the refusal is an OperationError");

  const shader = device.createShaderModule({ label: "salama diagnostics", code: `
    diagnostic(warning, derivative_uniformity);
    @compute @workgroup_size(1) fn main() {}
  ` });
  const info = await shader.getCompilationInfo();
  for (const message of info.messages) {
    check(message.type === "error" || message.type === "warning" || message.type === "info",
      "compilation message type");
    check(message.lineNum >= 0 && message.linePos >= 0 && message.offset >= 0 && message.length >= 0,
      "compilation message position");
  }

  const broken = device.createShaderModule({ code: "@compute @workgroup_size(1) fn main() { let x: u32 = 1.5; }" });
  const brokenInfo = await broken.getCompilationInfo();
  let errors = 0;
  for (const message of brokenInfo.messages) if (message.type === "error") errors++;
  check(errors >= 1, "an invalid shader reports an error message");

  const pipeline = await device.createComputePipelineAsync({ label: "salama async compute",
    layout: "auto", compute: { module: shader } });
  check(pipeline.label === "salama async compute", "async compute pipeline label");

  const vertex = device.createShaderModule({ code: `
    @vertex fn vertex(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
      let positions = array(vec2f(-1.0,-1.0), vec2f(3.0,-1.0), vec2f(-1.0,3.0));
      return vec4f(positions[i], 0.0, 1.0);
    }
    @fragment fn fragment() -> @location(0) vec4f { return vec4f(0.0,1.0,0.0,1.0); }
  ` });
  const render = await device.createRenderPipelineAsync({ label: "salama async render", layout: "auto",
    vertex: { module: vertex }, fragment: { module: vertex, targets: [{ format: "rgba8unorm" }] } });
  check(render.label === "salama async render", "async render pipeline label");

  let rejected: unknown = null;
  try {
    await device.createComputePipelineAsync({ layout: "auto", compute: { module: broken } });
  } catch (error) {
    rejected = error;
  }
  check(rejected instanceof GPUPipelineError, "an invalid module rejects with a GPUPipelineError");
  const failure = rejected as GPUPipelineError;
  check(failure.reason === "validation", "the rejection names its reason");
  check(failure.name === "GPUPipelineError", "the rejection is a DOMException by name");
  check(failure.message.length > 0, "the rejection carries Dawn's message");

  device.destroy();
  console.log("webgpu capabilities: ok");
}

await main();
