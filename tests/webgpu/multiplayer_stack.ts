// End-to-end multiplayer + graphics + audio + networking integration test:
// WebGPU compute + Skia Graphite OffscreenCanvas + Web Audio DSP +
// connected node:dgram UDP + net.BlockList + BroadcastChannel + URLPattern +
// URL.createObjectURL + WebSocket constants + WebCrypto SHA-256.

import { gpu, GPUBufferUsage, GPUMapMode } from "ferrits:webgpu";
import { OffscreenCanvas, Path2D } from "ferrits:canvas";
import * as dgram from "node:dgram";
import * as net from "node:net";

function check(cond: boolean, msg: string): void {
  if (!cond) throw new Error(msg);
}

async function main(): Promise<void> {
  // 1. WebGPU compute tick on live GPU
  const adapter = await gpu.requestAdapter();
  if (adapter === null) throw new Error("WebGPU adapter required");
  const device = await adapter.requestDevice();
  const shader = device.createShaderModule({
    code: `
      @group(0) @binding(0) var<storage, read_write> pos: array<f32>;
      @compute @workgroup_size(16)
      fn step(@builtin(global_invocation_id) id: vec3u) {
        if (id.x < arrayLength(&pos)) { pos[id.x] = pos[id.x] + 2.5; }
      }
    `,
  });
  const pipeline = device.createComputePipeline({ layout: "auto", compute: { module: shader } });
  const buf = device.createBuffer({
    size: 64,
    usage: GPUBufferUsage.STORAGE | GPUBufferUsage.COPY_DST | GPUBufferUsage.COPY_SRC,
  });
  const readback = device.createBuffer({
    size: 64,
    usage: GPUMapMode.READ | GPUBufferUsage.COPY_DST,
  });
  const initPos = new Float32Array(16);
  for (let i = 0; i < 16; i++) initPos[i] = i;
  device.queue.writeBuffer(buf, 0, initPos);
  const bg = device.createBindGroup({
    layout: pipeline.getBindGroupLayout(0),
    entries: [{ binding: 0, resource: { buffer: buf } }],
  });
  const enc = device.createCommandEncoder();
  const pass = enc.beginComputePass();
  pass.setPipeline(pipeline);
  pass.setBindGroup(0, bg);
  pass.dispatchWorkgroups(1);
  pass.end();
  enc.copyBufferToBuffer(buf, 0, readback, 0, 64);
  device.queue.submit([enc.finish()]);
  await readback.mapAsync(GPUMapMode.READ);
  const mapped = new Float32Array(readback.getMappedRange());
  check(mapped[0] === 2.5 && mapped[15] === 17.5, "WebGPU physics step verified");
  readback.unmap();
  buf.destroy();
  readback.destroy();
  device.destroy();

  // 2. Skia Graphite Canvas 2D offscreen HUD draw
  const canvas = new OffscreenCanvas(128, 128);
  const ctx = canvas.getContext("2d");
  if (ctx === null) throw new Error("2D context required");
  ctx.fillStyle = "#102030";
  ctx.fillRect(0, 0, 128, 128);
  const badge = new Path2D();
  badge.rect(16, 16, 64, 64);
  ctx.fillStyle = "#ff4020";
  ctx.fill(badge);
  const px = ctx.getImageData(32, 32, 1, 1).data;
  check(px[0] === 255 && px[1] === 64 && px[2] === 32 && px[3] === 255, "Skia Canvas 2D HUD pixel verified");

  // 3. Web Audio OfflineAudioContext SFX synthesis
  const audio = new OfflineAudioContext(1, 256, 44100);
  const osc = audio.createOscillator();
  const gain = audio.createGain();
  osc.frequency.value = 440;
  gain.gain.value = 0.5;
  osc.connect(gain);
  gain.connect(audio.destination);
  osc.start(0);
  const rendered = await audio.startRendering();
  const samples = rendered.getChannelData(0);
  let energy = 0;
  for (let i = 0; i < samples.length; i++) energy += Math.abs(samples[i]!);
  check(energy > 10, "Web Audio offline synthesis energy > 10");

  // 4. Connected UDP game-state packet exchange (`node:dgram`)
  const srv = dgram.createSocket("udp4");
  const cli = dgram.createSocket("udp4");
  let packetText = "";
  srv.on("message", (msg) => {
    packetText = new TextDecoder().decode(msg);
  });
  await srv.bind(0, "127.0.0.1");
  const port = srv.address().port;
  cli.setSendBufferSize(65536);
  await cli.connect(port, "127.0.0.1");
  check(cli.remoteAddress().port === port, "UDP connected remote port matches");
  cli.send(new TextEncoder().encode("tick:1:pos:2.5"));
  await new Promise((r) => setTimeout(r, 30));
  check(packetText === "tick:1:pos:2.5", "UDP packet delivered");
  cli.disconnect();
  await cli.close();
  await srv.close();

  // 5. Anti-abuse net.BlockList + URLPattern + BroadcastChannel + Blob URL + WebCrypto + WebSocket constants
  const bl = new net.BlockList();
  bl.addCIDR("198.51.100.0/24");
  check(bl.check("198.51.100.42") && !bl.check("127.0.0.1"), "net.BlockList filtering");

  const route = new URLPattern({ pathname: "/rooms/:room/player/:id(\\d+)" });
  const m = route.exec("https://play.example.com/rooms/arena1/player/7");
  check(m !== null && m.pathname.groups["room"] === "arena1" && m.pathname.groups["id"] === "7", "URLPattern match");

  const assetUrl = URL.createObjectURL(new Blob(["mesh"], { type: "application/octet-stream" }));
  check(assetUrl.startsWith("blob:"), "URL.createObjectURL");
  URL.revokeObjectURL(assetUrl);

  check(WebSocket.CONNECTING === 0 && WebSocket.OPEN === 1 && WebSocket.CLOSED === 3, "WebSocket constants");

  const lobbyA = new BroadcastChannel("arena1");
  const lobbyB = new BroadcastChannel("arena1");
  let broadcastGot = "";
  lobbyB.onmessage = (e) => { broadcastGot = String(e.data); };
  lobbyA.postMessage("match-start");
  await new Promise((r) => setTimeout(r, 20));
  check(broadcastGot === "match-start", "BroadcastChannel delivery");
  lobbyA.close();
  lobbyB.close();

  const digest = await crypto.subtle.digest("SHA-256", new TextEncoder().encode("tick:1:pos:2.5"));
  check(digest.byteLength === 32, "WebCrypto SHA-256 digest");

  console.log("multiplayer_stack: ok");
}

await main();
