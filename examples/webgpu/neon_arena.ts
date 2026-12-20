// Neon Arena — Flagship Web-Standard Native Game Showcase for ferrits.
//
// Combines the full graphics, audio, media, and input stack in one native AOT
// executable:
//   - WebGPU 3D instanced renderer on `canvasDevice()` with `presentMode: "mailbox"`
//   - Zero-copy Skia Graphite 2D HUD overlay (`createOverlay().beginTexture(tex)`)
//   - Game-grade Windowing (`drainEvents(true)` coalescing, `requestAnimationFrame`,
//     keyboard + mouse + `navigator.getGamepads()` + dual-rumble haptics)
//   - Spatial Web Audio (`AudioContext`, `PannerNode` HRTF laser & explosion synths)
//   - Optional live audio recording via `MediaStreamAudioDestinationNode` + `MediaRecorder`
//
// Run:
//     ferrits run --release examples/webgpu/neon_arena.ts
//
// Environment variables:
//   FERRITS_FRAMES=<n>   Stop after N frames (default: run until closed)
//   FERRITS_RECORD=1     Capture spatial Web Audio into an in-memory WebM Blob

import { Window } from "ferrits:window";
import {
  gpu,
  GPUBufferUsage,
  GPUTextureUsage,
  type GPUDevice,
  type GPUTexture,
  type GPUTextureView,
} from "ferrits:webgpu";
import { canvasDevice, createOverlay } from "ferrits:canvas";
import { AudioContext } from "ferrits:audio";
import { MediaRecorder, type BlobEvent } from "ferrits:media";

const MAX_FRAMES = Number(process.env["FERRITS_FRAMES"] ?? "0");
const RECORD_AUDIO = process.env["FERRITS_RECORD"] === "1";

const MAX_ENTITIES = 512;
const INSTANCE_FLOATS = 8; // vec4(x, y, z, scale), vec4(r, g, b, emissive)

const SHADER = `
struct Camera {
  viewProj: mat4x4f,
  lightDir: vec4f,
}

struct Entity {
  posScale: vec4f,
  colorGlow: vec4f,
}

@group(0) @binding(0) var<uniform> cam: Camera;
@group(0) @binding(1) var<storage, read> entities: array<Entity>;

struct VSOut {
  @builtin(position) clipPos: vec4f,
  @location(0) normal: vec3f,
  @location(1) colorGlow: vec4f,
}

@vertex fn vs(
  @location(0) pos: vec3f,
  @location(1) normal: vec3f,
  @builtin(instance_index) id: u32,
) -> VSOut {
  let e = entities[id];
  let world = pos * e.posScale.w + e.posScale.xyz;
  var out: VSOut;
  out.clipPos = cam.viewProj * vec4f(world, 1.0);
  out.normal = normal;
  out.colorGlow = e.colorGlow;
  return out;
}

@fragment fn fs(in: VSOut) -> @location(0) vec4f {
  let ndl = max(dot(normalize(in.normal), normalize(cam.lightDir.xyz)), 0.18);
  let lit = in.colorGlow.rgb * (ndl + in.colorGlow.w * 0.65);
  return vec4f(lit, 1.0);
}
`;

interface Enemy {
  x: number;
  z: number;
  vx: number;
  vz: number;
  hp: number;
  radius: number;
}

interface Bullet {
  x: number;
  z: number;
  vx: number;
  vz: number;
  ttl: number;
}

interface Spark {
  x: number;
  y: number;
  z: number;
  vx: number;
  vy: number;
  vz: number;
  ttl: number;
  r: number;
  g: number;
  b: number;
}

function buildCubeMesh(): { vertices: Float32Array; indices: Uint16Array } {
  const faces: number[][] = [
    [0, 0, 1], [0, 0, -1],
    [1, 0, 0], [-1, 0, 0],
    [0, 1, 0], [0, -1, 0],
  ];
  const verts: number[] = [];
  const idx: number[] = [];
  for (let f = 0; f < faces.length; f++) {
    const n = faces[f]!;
    const u = n[0] !== 0 ? [0, 1, 0] : [1, 0, 0];
    const v = n[1] !== 0 ? [0, 0, 1] : (n[0] !== 0 ? [0, 0, 1] : [0, 1, 0]);
    for (let c = 0; c < 4; c++) {
      const s = c === 0 || c === 3 ? -0.5 : 0.5;
      const t = c < 2 ? -0.5 : 0.5;
      verts.push(
        n[0]! * 0.5 + u[0]! * s + v[0]! * t,
        n[1]! * 0.5 + u[1]! * s + v[1]! * t,
        n[2]! * 0.5 + u[2]! * s + v[2]! * t,
        n[0]!, n[1]!, n[2]!,
      );
    }
    const base = f * 4;
    idx.push(base, base + 1, base + 2, base, base + 2, base + 3);
  }
  return { vertices: new Float32Array(verts), indices: new Uint16Array(idx) };
}

function makeViewProj(
  out: Float32Array,
  eyeX: number, eyeY: number, eyeZ: number,
  atX: number, atY: number, atZ: number,
  aspect: number,
): void {
  const f = 1 / Math.tan((52 * Math.PI) / 360);
  const near = 0.5;
  const far = 120;
  let zx = eyeX - atX, zy = eyeY - atY, zz = eyeZ - atZ;
  const zLen = Math.hypot(zx, zy, zz) || 1;
  zx /= zLen; zy /= zLen; zz /= zLen;
  let xx = zz, xy = 0, xz = -zx;
  const xLen = Math.hypot(xx, xy, xz) || 1;
  xx /= xLen; xy /= xLen; xz /= xLen;
  const yx = zy * xz - zz * xy;
  const yy = zz * xx - zx * xz;
  const yz = zx * xy - zy * xx;
  const tx = -(xx * eyeX + xy * eyeY + xz * eyeZ);
  const ty = -(yx * eyeX + yy * eyeY + yz * eyeZ);
  const tz = -(zx * eyeX + zy * eyeY + zz * eyeZ);
  const p0 = f / Math.max(0.1, aspect);
  const p5 = f;
  const p10 = far / (near - far);
  const p14 = (far * near) / (near - far);
  out[0] = p0 * xx; out[1] = p5 * yx; out[2] = p10 * zx; out[3] = -zx;
  out[4] = p0 * xy; out[5] = p5 * yy; out[6] = p10 * zy; out[7] = -zy;
  out[8] = p0 * xz; out[9] = p5 * yz; out[10] = p10 * zz; out[11] = -zz;
  out[12] = p0 * tx; out[13] = p5 * ty; out[14] = p10 * tz + p14; out[15] = -tz;
}

class SpatialSynth {
  readonly ctx: AudioContext;
  private recorder: MediaRecorder | null = null;
  private recordedBytes = 0;

  constructor(record: boolean) {
    this.ctx = new AudioContext({ latencyHint: "interactive" });
    if (record) {
      const dest = this.ctx.createMediaStreamDestination();
      const rec = new MediaRecorder(dest.stream, { mimeType: "audio/webm;codecs=opus" });
      rec.ondataavailable = (ev: BlobEvent) => { this.recordedBytes += ev.data.size; };
      rec.start(250);
      this.recorder = rec;
    }
  }

  playShot(x: number, z: number): void {
    const now = this.ctx.currentTime;
    const osc = this.ctx.createOscillator();
    const gain = this.ctx.createGain();
    const pan = this.ctx.createPanner();
    pan.panningModel = "HRTF";
    pan.positionX.setValueAtTime(x * 0.25, now);
    pan.positionZ.setValueAtTime(z * 0.25, now);
    osc.type = "sawtooth";
    osc.frequency.setValueAtTime(880, now);
    osc.frequency.exponentialRampToValueAtTime(190, now + 0.09);
    gain.gain.setValueAtTime(0.14, now);
    gain.gain.exponentialRampToValueAtTime(0.001, now + 0.09);
    osc.connect(gain);
    gain.connect(pan);
    pan.connect(this.ctx.destination);
    osc.start(now);
    osc.stop(now + 0.1);
  }

  playHit(x: number, z: number): void {
    const now = this.ctx.currentTime;
    const osc = this.ctx.createOscillator();
    const gain = this.ctx.createGain();
    const pan = this.ctx.createPanner();
    pan.panningModel = "HRTF";
    pan.positionX.setValueAtTime(x * 0.25, now);
    pan.positionZ.setValueAtTime(z * 0.25, now);
    osc.type = "triangle";
    osc.frequency.setValueAtTime(160, now);
    osc.frequency.exponentialRampToValueAtTime(42, now + 0.18);
    gain.gain.setValueAtTime(0.24, now);
    gain.gain.exponentialRampToValueAtTime(0.001, now + 0.18);
    osc.connect(gain);
    gain.connect(pan);
    pan.connect(this.ctx.destination);
    osc.start(now);
    osc.stop(now + 0.2);
  }

  async close(): Promise<number> {
    if (this.recorder !== null && this.recorder.state !== "inactive") {
      const done = new Promise<void>((resolve) => { this.recorder!.onstop = () => resolve(); });
      this.recorder.stop();
      await done;
    }
    await this.ctx.close();
    return this.recordedBytes;
  }
}

async function main(): Promise<void> {
  const device: GPUDevice = canvasDevice();
  const window = new Window({
    width: 1280,
    height: 720,
    title: "Neon Arena — ferrits WebGPU + Skia HUD + Spatial Audio",
    gamepads: true,
  });
  window.setMinSize(640, 360);

  const surface = gpu.getContext(window);
  const format = gpu.getPreferredCanvasFormat();
  surface.configure({
    device,
    format,
    usage: GPUTextureUsage.RENDER_ATTACHMENT | GPUTextureUsage.TEXTURE_BINDING,
    alphaMode: "opaque",
    presentMode: "mailbox",
  });

  const overlay = createOverlay();
  const synth = new SpatialSynth(RECORD_AUDIO);

  const mesh = buildCubeMesh();
  const vbuf = device.createBuffer({
    size: mesh.vertices.byteLength,
    usage: GPUBufferUsage.VERTEX | GPUBufferUsage.COPY_DST,
  });
  device.queue.writeBuffer(vbuf, 0, mesh.vertices);
  const ibuf = device.createBuffer({
    size: mesh.indices.byteLength,
    usage: GPUBufferUsage.INDEX | GPUBufferUsage.COPY_DST,
  });
  device.queue.writeBuffer(ibuf, 0, mesh.indices);

  const cameraBuf = device.createBuffer({
    size: 80, // mat4x4f (64) + vec4f lightDir (16)
    usage: GPUBufferUsage.UNIFORM | GPUBufferUsage.COPY_DST,
  });
  const instanceData = new Float32Array(MAX_ENTITIES * INSTANCE_FLOATS);
  const instanceBuf = device.createBuffer({
    size: instanceData.byteLength,
    usage: GPUBufferUsage.STORAGE | GPUBufferUsage.COPY_DST,
  });

  const module = device.createShaderModule({ code: SHADER });
  const pipeline = device.createRenderPipeline({
    layout: "auto",
    vertex: {
      module,
      entryPoint: "vs",
      buffers: [{
        arrayStride: 24,
        attributes: [
          { shaderLocation: 0, offset: 0, format: "float32x3" },
          { shaderLocation: 1, offset: 12, format: "float32x3" },
        ],
      }],
    },
    fragment: {
      module,
      entryPoint: "fs",
      targets: [{ format }],
    },
    primitive: { topology: "triangle-list", cullMode: "back" },
    depthStencil: { format: "depth24plus", depthWriteEnabled: true, depthCompare: "less" },
  });

  const bindGroup = device.createBindGroup({
    layout: pipeline.getBindGroupLayout(0),
    entries: [
      { binding: 0, resource: { buffer: cameraBuf } },
      { binding: 1, resource: { buffer: instanceBuf } },
    ],
  });

  let depthTex: GPUTexture | null = null;
  let depthView: GPUTextureView | null = null;
  let depthW = 0;
  let depthH = 0;

  const ensureDepth = (w: number, h: number): GPUTextureView => {
    if (depthTex !== null && depthW === w && depthH === h && depthView !== null) return depthView;
    if (depthTex !== null) depthTex.destroy();
    depthTex = device.createTexture({
      size: [w, h],
      format: "depth24plus",
      usage: GPUTextureUsage.RENDER_ATTACHMENT,
    });
    depthView = depthTex.createView();
    depthW = w;
    depthH = h;
    return depthView;
  };

  // Game state
  const keys = new Set<string>();
  let playerX = 0;
  let playerZ = 0;
  let aimX = 0;
  let aimZ = -1;
  let hp = 100;
  let score = 0;
  let wave = 1;
  let fireCooldown = 0;
  let spawnTimer = 0;
  const enemies: Enemy[] = [];
  const bullets: Bullet[] = [];
  const sparks: Spark[] = [];

  const spawnEnemy = (): void => {
    const angle = Math.random() * Math.PI * 2;
    const dist = 16 + Math.random() * 6;
    enemies.push({
      x: Math.cos(angle) * dist,
      z: Math.sin(angle) * dist,
      vx: 0,
      vz: 0,
      hp: 2 + Math.floor(wave / 2),
      radius: 0.75,
    });
  };
  for (let i = 0; i < 6; i++) spawnEnemy();

  const camFloats = new Float32Array(20);
  camFloats[16] = 0.4; camFloats[17] = 0.85; camFloats[18] = 0.35; camFloats[19] = 0;

  let frames = 0;
  let lastTs = performance.now();
  let smoothFps = 60;

  const finished = new Promise<void>((resolve) => {
    const step = (ts: number): void => {
      if (window.closed) {
        resolve();
        return;
      }
      const dt = Math.min(0.05, Math.max(0.001, (ts - lastTs) / 1000));
      lastTs = ts;
      smoothFps = smoothFps * 0.92 + (1 / dt) * 0.08;

      // 1. Drain coalesced input events in one synchronous batch
      const events = window.drainEvents(true);
      for (let i = 0; i < events.length; i++) {
        const ev = events[i]!;
        if (ev.type === "closeRequest") {
          window.close();
          resolve();
          return;
        }
        if (ev.type === "keyDown") {
          keys.add(ev.code);
          if (ev.code === "Escape") {
            window.close();
            resolve();
            return;
          }
        } else if (ev.type === "keyUp") {
          keys.delete(ev.code);
        } else if (ev.type === "pointerMove") {
          const nx = (ev.x / Math.max(1, window.width)) * 2 - 1;
          const ny = (ev.y / Math.max(1, window.height)) * 2 - 1;
          const len = Math.hypot(nx, ny) || 1;
          aimX = nx / len;
          aimZ = ny / len;
        }
      }

      // 2. Keyboard + Gamepad input
      let moveX = (keys.has("KeyD") || keys.has("ArrowRight") ? 1 : 0)
                - (keys.has("KeyA") || keys.has("ArrowLeft") ? 1 : 0);
      let moveZ = (keys.has("KeyS") || keys.has("ArrowDown") ? 1 : 0)
                - (keys.has("KeyW") || keys.has("ArrowUp") ? 1 : 0);
      let firing = keys.has("Space");
      const pads = navigator.getGamepads();
      let activePad = pads.length > 0 ? pads[0] ?? null : null;
      if (activePad !== null && activePad.connected) {
        const ax0 = activePad.axes[0] ?? 0;
        const ax1 = activePad.axes[1] ?? 0;
        if (Math.abs(ax0) > 0.15) moveX += ax0;
        if (Math.abs(ax1) > 0.15) moveZ += ax1;
        const ax2 = activePad.axes[2] ?? 0;
        const ax3 = activePad.axes[3] ?? 0;
        if (Math.hypot(ax2, ax3) > 0.25) {
          const l = Math.hypot(ax2, ax3);
          aimX = ax2 / l;
          aimZ = ax3 / l;
          firing = true;
        }
        if (activePad.buttons[7]?.pressed) firing = true;
      }

      const mLen = Math.hypot(moveX, moveZ);
      if (mLen > 0.01) {
        const speed = 9.5;
        playerX = Math.max(-14, Math.min(14, playerX + (moveX / Math.max(1, mLen)) * speed * dt));
        playerZ = Math.max(-14, Math.min(14, playerZ + (moveZ / Math.max(1, mLen)) * speed * dt));
      }

      // Auto-fire demo pulse when running automated frame count or holding fire
      fireCooldown -= dt;
      if ((firing || MAX_FRAMES > 0) && fireCooldown <= 0) {
        fireCooldown = 0.14;
        bullets.push({
          x: playerX + aimX * 0.9,
          z: playerZ + aimZ * 0.9,
          vx: aimX * 26,
          vz: aimZ * 26,
          ttl: 1.4,
        });
        synth.playShot(playerX, playerZ);
      }

      // 3. Update simulation
      for (let i = bullets.length - 1; i >= 0; i--) {
        const b = bullets[i]!;
        b.x += b.vx * dt;
        b.z += b.vz * dt;
        b.ttl -= dt;
        if (b.ttl <= 0) bullets.splice(i, 1);
      }

      spawnTimer -= dt;
      if (spawnTimer <= 0 && enemies.length < 48) {
        spawnEnemy();
        spawnTimer = Math.max(0.25, 1.3 - wave * 0.08);
      }

      for (let i = enemies.length - 1; i >= 0; i--) {
        const e = enemies[i]!;
        const dx = playerX - e.x;
        const dz = playerZ - e.z;
        const dist = Math.hypot(dx, dz) || 1;
        const spd = 3.2 + wave * 0.25;
        e.vx = (dx / dist) * spd;
        e.vz = (dz / dist) * spd;
        e.x += e.vx * dt;
        e.z += e.vz * dt;

        // Bullet collisions
        let dead = false;
        for (let j = bullets.length - 1; j >= 0; j--) {
          const b = bullets[j]!;
          if (Math.hypot(b.x - e.x, b.z - e.z) < e.radius + 0.3) {
            bullets.splice(j, 1);
            e.hp -= 1;
            if (e.hp <= 0) {
              dead = true;
              score += 100;
              wave = 1 + Math.floor(score / 1000);
              synth.playHit(e.x, e.z);
              for (let k = 0; k < 8 && sparks.length < 180; k++) {
                const a = Math.random() * Math.PI * 2;
                sparks.push({
                  x: e.x, y: 0.6, z: e.z,
                  vx: Math.cos(a) * (4 + Math.random() * 6),
                  vy: 3 + Math.random() * 5,
                  vz: Math.sin(a) * (4 + Math.random() * 6),
                  ttl: 0.45,
                  r: 1.0, g: 0.35, b: 0.9,
                });
              }
              if (activePad !== null && activePad.vibrationActuator.effects.includes("dual-rumble")) {
                void activePad.vibrationActuator.playEffect("dual-rumble", {
                  duration: 60, strongMagnitude: 0.5, weakMagnitude: 0.3,
                });
              }
              break;
            }
          }
        }
        if (dead) {
          enemies.splice(i, 1);
          continue;
        }
        if (dist < 1.2) {
          hp = Math.max(0, hp - 12 * dt);
        }
      }

      for (let i = sparks.length - 1; i >= 0; i--) {
        const s = sparks[i]!;
        s.x += s.vx * dt;
        s.y = Math.max(0.1, s.y + s.vy * dt);
        s.vy -= 14 * dt;
        s.z += s.vz * dt;
        s.ttl -= dt;
        if (s.ttl <= 0) sparks.splice(i, 1);
      }

      // 4. Pack instance buffer (arena tiles + player + enemies + bullets + sparks)
      let count = 0;
      const pushInst = (x: number, y: number, z: number, sc: number, r: number, g: number, b: number, glow: number): void => {
        if (count >= MAX_ENTITIES) return;
        const o = count * INSTANCE_FLOATS;
        instanceData[o] = x; instanceData[o + 1] = y; instanceData[o + 2] = z; instanceData[o + 3] = sc;
        instanceData[o + 4] = r; instanceData[o + 5] = g; instanceData[o + 6] = b; instanceData[o + 7] = glow;
        count += 1;
      };
      // Arena corner pillars
      for (let gx = -14; gx <= 14; gx += 7) {
        pushInst(gx, 0.5, -14.5, 1.0, 0.14, 0.28, 0.52, 0.4);
        pushInst(gx, 0.5, 14.5, 1.0, 0.14, 0.28, 0.52, 0.4);
      }
      // Player core
      pushInst(playerX, 0.65, playerZ, 1.15, 0.1, 0.95, 1.0, 0.9);
      for (let i = 0; i < enemies.length; i++) {
        const e = enemies[i]!;
        pushInst(e.x, 0.6, e.z, 1.0, 1.0, 0.22, 0.45, 0.7);
      }
      for (let i = 0; i < bullets.length; i++) {
        const b = bullets[i]!;
        pushInst(b.x, 0.55, b.z, 0.35, 1.0, 0.95, 0.25, 1.0);
      }
      for (let i = 0; i < sparks.length; i++) {
        const s = sparks[i]!;
        pushInst(s.x, s.y, s.z, 0.25 * (s.ttl / 0.45), s.r, s.g, s.b, 1.0);
      }

      // 5. WebGPU 3D pass
      const tex = surface.getCurrentTexture();
      const pw = tex.width;
      const ph = tex.height;
      makeViewProj(camFloats, playerX * 0.4, 21, playerZ * 0.4 + 17, playerX * 0.2, 0, playerZ * 0.2, pw / Math.max(1, ph));
      device.queue.writeBuffer(cameraBuf, 0, camFloats);
      device.queue.writeBuffer(instanceBuf, 0, instanceData.subarray(0, count * INSTANCE_FLOATS));

      const enc = device.createCommandEncoder();
      const pass = enc.beginRenderPass({
        colorAttachments: [{
          view: tex.createView(),
          clearValue: [0.03, 0.04, 0.08, 1],
          loadOp: "clear",
          storeOp: "store",
        }],
        depthStencilAttachment: {
          view: ensureDepth(pw, ph),
          depthClearValue: 1.0,
          depthLoadOp: "clear",
          depthStoreOp: "store",
        },
      });
      pass.setPipeline(pipeline);
      pass.setBindGroup(0, bindGroup);
      pass.setVertexBuffer(0, vbuf);
      pass.setIndexBuffer(ibuf, "uint16");
      pass.drawIndexed(mesh.indices.length, count);
      pass.end();
      device.queue.submit([enc.finish()]);

      // 6. Zero-copy Skia Graphite 2D HUD composited directly onto the swapchain texture
      const hud = overlay.beginTexture(tex);
      hud.fillStyle = "rgba(8, 12, 24, 0.72)";
      hud.fillRect(16, 16, 260, 86);
      hud.fillStyle = "#18f0ff";
      hud.font = "bold 20px sans-serif";
      hud.fillText(`NEON ARENA  W${wave}`, 28, 44);
      hud.fillStyle = "#e8f2ff";
      hud.font = "15px sans-serif";
      hud.fillText(`SCORE ${score}   FPS ${Math.round(smoothFps)}`, 28, 68);
      // Health bar (batched solid rects!)
      hud.fillStyle = "#26304a";
      hud.fillRect(28, 78, 224, 12);
      hud.fillStyle = hp > 40 ? "#2ef29b" : "#ff3d6e";
      hud.fillRect(28, 78, Math.round(224 * (hp / 100)), 12);
      overlay.present();

      frames += 1;
      if (MAX_FRAMES > 0 && frames >= MAX_FRAMES) {
        window.close();
        resolve();
        return;
      }
      window.requestAnimationFrame(step);
    };
    window.requestAnimationFrame(step);
  });

  await finished;
  if (depthTex !== null) depthTex.destroy();
  vbuf.destroy();
  ibuf.destroy();
  cameraBuf.destroy();
  instanceBuf.destroy();
  const audioBytes = await synth.close();
  console.log(`neon_arena: ok (${frames} frames, audioRecorded=${audioBytes}B)`);
}

await main();
