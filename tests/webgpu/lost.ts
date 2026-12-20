import { gpu, GPUDeviceLostInfo } from "ferrits:webgpu";

function check(value: boolean, message: string): void {
  if (!value) throw new Error(message);
}

async function main(): Promise<void> {
  const adapter = await gpu.requestAdapter();
  if (adapter === null) throw new Error("WebGPU adapter required");
  const device = await adapter.requestDevice({ label: "salama lost" });

  // One promise a device, which is what `[SameObject]` says of it, and it is
  // pending while the device is alive rather than rejected.
  check(device.lost === device.lost, "one promise a device");
  let settled = false;
  device.lost.then(() => { settled = true; });
  await Promise.resolve();
  await Promise.resolve();
  check(!settled, "a live device is not lost");

  // Asked for before the loss and after it: both answer the same reason.
  const waiting = device.lost;
  device.destroy();
  const info = await waiting;
  check(info instanceof GPUDeviceLostInfo, "the loss is a GPUDeviceLostInfo");
  check(info.reason === "destroyed", "destroying a device loses it with a reason");
  check(info.message.length > 0, "the loss carries the runtime's message");
  const again = await device.lost;
  check(again === info, "the promise is the same one afterwards");

  // A device that was never asked for its loss is still destroyed cleanly,
  // which is the path every other fixture takes.
  const second = await (await gpu.requestAdapter())!.requestDevice();
  second.destroy();
  console.log("webgpu lost: ok", info.reason);
}

await main();
