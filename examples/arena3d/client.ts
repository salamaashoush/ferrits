// Desktop 3D client (`@ferrits/raylib` + `@ferrits/stb_image` + `@ferrits/lz4` + `ws`)
// and automated `--headless` E2E client for the Multiplayer 3D Physics Arena.
//
// Interactive mode (default):
//   ./arena3d_client --url=ws://127.0.0.1:8765/arena --name=alice [--minimap=out.png]
//   Controls: WASD/Arrows move | SPACE jump | F/Shift shockwave | Q/E orbit | M export minimap PNG | ESC quit
//
// Headless E2E mode (no display/GL required, compatible with `--release --rc-check`):
//   ./arena3d_client --headless --url=ws://127.0.0.1:<port>/arena --ticks=40 --name=p1 --minimap=/tmp/minimap.png

import { writeFileSync } from "node:fs";
import { Camera3D, Key, draw, draw3d, frame, gl, input, window } from "../../packages/raylib/index.ts";
import { Rectangle, Vector2, Vector3 } from "@ferrits/math/linear";
import {
  BLACK,
  BLUE,
  Color,
  DARKBLUE,
  DARKGRAY,
  GOLD,
  GREEN,
  LIGHTGRAY,
  LIME,
  MAGENTA,
  ORANGE,
  PURPLE,
  RED,
  SKYBLUE,
  WHITE,
} from "@ferrits/math/colors";
import {
  BODY_KIND_CRATE,
  BODY_KIND_PLAYER,
  BTN_IMPULSE,
  BTN_JUMP,
  INPUT_PACKET_BYTES,
  MSG_PONG,
  MSG_SNAPSHOT,
  MSG_WELCOME,
  PING_PACKET_BYTES,
  SnapshotBuffer,
  decodePong,
  decodeWelcome,
  encodeInputInto,
  encodePingInto,
  packetType,
} from "./protocol.ts";
import { MINIMAP_THUMB_SIZE, renderMinimapWithThumbnail } from "./minimap.ts";

function parseStringFlag(prefix: string, fallback: string): string {
  for (let i = 2; i < process.argv.length; i++) {
    const arg = process.argv[i]!;
    if (arg.startsWith(prefix)) return arg.slice(prefix.length);
  }
  return fallback;
}

function parseIntFlag(prefix: string, fallback: number): number {
  for (let i = 2; i < process.argv.length; i++) {
    const arg = process.argv[i]!;
    if (arg.startsWith(prefix)) {
      const n = Number.parseInt(arg.slice(prefix.length), 10);
      if (Number.isFinite(n) && n >= 0) return n;
    }
  }
  return fallback;
}

function hasFlag(flag: string): boolean {
  for (let i = 2; i < process.argv.length; i++) {
    if (process.argv[i] === flag) return true;
  }
  return false;
}

const serverUrl = parseStringFlag("--url=", "ws://127.0.0.1:8765/arena");
const playerName = parseStringFlag("--name=", "player");
const minimapPath = parseStringFlag("--minimap=", "");
const headless = hasFlag("--headless");
const targetTicks = parseIntFlag("--ticks=", headless ? 40 : 0);

const WALL_HALF_SPAN = 7.5;
const WALL_HEIGHT = 2.0;
const TICK_MS = 1000 / 60;

// Three reusable snapshot buffers rotated by reference (zero copy, zero per-tick allocation).
let prevSnap = new SnapshotBuffer();
let currSnap = new SnapshotBuffer();
let stagingSnap = new SnapshotBuffer();

const inputBuf = new Uint8Array(INPUT_PACKET_BYTES);
const pingBuf = new Uint8Array(PING_PACKET_BYTES);
const interpScratch = new Float32Array(7);

let myPlayerId = 0;
let myBodyId = 0;
let arenaHalf = 12;
let connected = false;
let closed = false;
let hasCurrSnap = false;
let hasPrevSnap = false;
let currSnapTimeMs = 0;
let snapshotsReceived = 0;
let inputSeq = 0;
let totalRawBytes = 0;
let totalCompressedBytes = 0;
let lastBodyCount = 0;
let lastPlayerCount = 0;
let lastTick = 0;
let lastRawBytes = 0;
let lastCompressedBytes = 0;
let allFinite = true;
let maxDisplacement = 0;

// RTT ping/pong & interpolation counters
let pingsSent = 0;
let pongsReceived = 0;
let lastRttMs = 0;
let totalRttMs = 0;
let interpFrames = 0;

// Record initial body positions on the first snapshot so headless E2E mode
// can verify bodies actually moved under gravity + player impulses.
const initialPos = new Map<number, number[]>();

function clamp(v: number, lo: number, hi: number): number {
  if (v < lo) return lo;
  if (v > hi) return hi;
  return v;
}

/**
 * Interpolate body `currIdx` smoothly between `prev` and `curr` at blend factor `alpha` in `[0, 1]`.
 * Uses linear interpolation (`lerp`) for position and shortest-arc normalized linear
 * interpolation (`nlerp`) for the orientation quaternion. Writes `[px, py, pz, qx, qy, qz, qw]` into `out7`.
 */
function interpolateBody(
  prev: SnapshotBuffer,
  curr: SnapshotBuffer,
  currIdx: number,
  alpha: number,
  out7: Float32Array,
): void {
  const id = curr.bodyId(currIdx);
  const p1x = curr.bodyPx(currIdx);
  const p1y = curr.bodyPy(currIdx);
  const p1z = curr.bodyPz(currIdx);
  let q1x = curr.bodyQx(currIdx);
  let q1y = curr.bodyQy(currIdx);
  let q1z = curr.bodyQz(currIdx);
  let q1w = curr.bodyQw(currIdx);

  // Fast O(1) lookup at the same slot; fallback to linear scan when entity list shifts.
  let prevIdx = -1;
  if (hasPrevSnap) {
    if (currIdx < prev.bodyCount && prev.bodyId(currIdx) === id) {
      prevIdx = currIdx;
    } else {
      for (let j = 0; j < prev.bodyCount; j++) {
        if (prev.bodyId(j) === id) {
          prevIdx = j;
          break;
        }
      }
    }
  }

  if (prevIdx < 0) {
    out7[0] = p1x;
    out7[1] = p1y;
    out7[2] = p1z;
    out7[3] = q1x;
    out7[4] = q1y;
    out7[5] = q1z;
    out7[6] = q1w;
    return;
  }

  const p0x = prev.bodyPx(prevIdx);
  const p0y = prev.bodyPy(prevIdx);
  const p0z = prev.bodyPz(prevIdx);
  const q0x = prev.bodyQx(prevIdx);
  const q0y = prev.bodyQy(prevIdx);
  const q0z = prev.bodyQz(prevIdx);
  const q0w = prev.bodyQw(prevIdx);

  // Position lerp
  out7[0] = p0x + (p1x - p0x) * alpha;
  out7[1] = p0y + (p1y - p0y) * alpha;
  out7[2] = p0z + (p1z - p0z) * alpha;

  // Shortest-arc quaternion nlerp
  const dot = q0x * q1x + q0y * q1y + q0z * q1z + q0w * q1w;
  if (dot < 0) {
    q1x = -q1x;
    q1y = -q1y;
    q1z = -q1z;
    q1w = -q1w;
  }
  let rx = q0x + (q1x - q0x) * alpha;
  let ry = q0y + (q1y - q0y) * alpha;
  let rz = q0z + (q1z - q0z) * alpha;
  let rw = q0w + (q1w - q0w) * alpha;
  const norm = Math.sqrt(rx * rx + ry * ry + rz * rz + rw * rw);
  if (norm > 1e-6) {
    const inv = 1.0 / norm;
    rx *= inv;
    ry *= inv;
    rz *= inv;
    rw *= inv;
  } else {
    rx = 0;
    ry = 0;
    rz = 0;
    rw = 1;
  }
  out7[3] = rx;
  out7[4] = ry;
  out7[5] = rz;
  out7[6] = rw;
}

function sendPing(ws: WebSocket): void {
  if (closed || ws.readyState !== WebSocket.OPEN) return;
  encodePingInto(pingBuf, performance.now());
  ws.send(pingBuf);
  pingsSent++;
}

function trackSnapshotStats(): void {
  snapshotsReceived++;
  totalRawBytes += currSnap.rawBytes;
  totalCompressedBytes += currSnap.compressedBytes;
  lastTick = currSnap.tick;
  lastBodyCount = currSnap.bodyCount;
  lastPlayerCount = currSnap.playerCount;
  lastRawBytes = currSnap.rawBytes;
  lastCompressedBytes = currSnap.compressedBytes;

  for (let i = 0; i < currSnap.bodyCount; i++) {
    const id = currSnap.bodyId(i);
    const px = currSnap.bodyPx(i);
    const py = currSnap.bodyPy(i);
    const pz = currSnap.bodyPz(i);
    const qx = currSnap.bodyQx(i);
    const qy = currSnap.bodyQy(i);
    const qz = currSnap.bodyQz(i);
    const qw = currSnap.bodyQw(i);

    if (
      !Number.isFinite(px) ||
      !Number.isFinite(py) ||
      !Number.isFinite(pz) ||
      !Number.isFinite(qx) ||
      !Number.isFinite(qy) ||
      !Number.isFinite(qz) ||
      !Number.isFinite(qw)
    ) {
      allFinite = false;
      continue;
    }

    const start = initialPos.get(id);
    if (start === undefined) {
      initialPos.set(id, [px, py, pz]);
    } else {
      const dx = px - start[0]!;
      const dy = py - start[1]!;
      const dz = pz - start[2]!;
      const disp = Math.sqrt(dx * dx + dy * dy + dz * dz);
      if (disp > maxDisplacement) {
        maxDisplacement = disp;
      }
    }
  }
}

function handleIncomingPacket(data: Uint8Array): void {
  const kind = packetType(data);
  if (kind === MSG_WELCOME) {
    const info = decodeWelcome(data);
    if (info !== null) {
      myPlayerId = info.playerId;
      myBodyId = info.bodyId;
      arenaHalf = info.arenaHalf;
    }
    return;
  }
  if (kind === MSG_PONG) {
    const sentMs = decodePong(data);
    if (Number.isFinite(sentMs)) {
      const rtt = Math.max(0, performance.now() - sentMs);
      lastRttMs = rtt;
      totalRttMs += rtt;
      pongsReceived++;
    }
    return;
  }
  if (kind === MSG_SNAPSHOT) {
    if (stagingSnap.decodePacket(data)) {
      // Rotate staging -> curr -> prev with zero copies & zero allocations.
      const recycled = prevSnap;
      prevSnap = currSnap;
      currSnap = stagingSnap;
      stagingSnap = recycled;
      if (hasCurrSnap) {
        hasPrevSnap = true;
      }
      hasCurrSnap = true;
      currSnapTimeMs = performance.now();
      trackSnapshotStats();
    }
  }
}

function exportMinimap(outPath: string): number {
  if (!hasCurrSnap) return 0;
  const result = renderMinimapWithThumbnail(currSnap, myBodyId, arenaHalf);
  if (result.thumbRgba.length !== MINIMAP_THUMB_SIZE * MINIMAP_THUMB_SIZE * 4) {
    throw new Error("Arena3D minimap 64x64 thumbnail resize produced unexpected byte length");
  }
  if (outPath !== "") {
    writeFileSync(outPath, result.png);
  }
  return result.png.length;
}

async function runHeadless(): Promise<void> {
  // Deterministic input phase per client name so multiple headless clients
  // steer from opposite directions into the central crate tower.
  let nameHash = 0;
  for (let i = 0; i < playerName.length; i++) {
    nameHash = (nameHash * 31 + playerName.charCodeAt(i)) & 0xffff;
  }
  const phase = (nameHash % 16) * 0.392699;

  await new Promise<void>((resolve, reject) => {
    const ws = new WebSocket(serverUrl);
    let sendTimer: ReturnType<typeof setInterval> | null = null;
    let finished = false;

    const cleanup = (): void => {
      if (sendTimer !== null) {
        clearInterval(sendTimer);
        sendTimer = null;
      }
    };

    const finish = (errMsg: string | null): void => {
      if (finished) return;
      finished = true;
      cleanup();
      if (errMsg !== null) {
        reject(new Error(errMsg));
      } else {
        resolve();
      }
    };

    ws.on("open", () => {
      connected = true;
      sendPing(ws);
      sendTimer = setInterval(() => {
        if (closed || ws.readyState !== WebSocket.OPEN) return;
        inputSeq++;
        const t = inputSeq * 0.14 + phase;
        const moveX = Math.cos(t);
        const moveZ = Math.sin(t);
        let buttons = 0;
        if (inputSeq % 12 === 3) buttons |= BTN_JUMP;
        if (inputSeq % 15 === 6) buttons |= BTN_IMPULSE;
        encodeInputInto(inputBuf, inputSeq, buttons, moveX, moveZ, t);
        ws.send(inputBuf);

        // Periodic RTT ping every 10 ticks.
        if (inputSeq % 10 === 0) {
          sendPing(ws);
        }

        // Exercise snapshot lerp + shortest-arc quaternion nlerp between server ticks.
        if (hasPrevSnap && hasCurrSnap) {
          const alpha = clamp((performance.now() - currSnapTimeMs) / TICK_MS, 0, 1);
          for (let i = 0; i < currSnap.bodyCount; i++) {
            interpolateBody(prevSnap, currSnap, i, alpha, interpScratch);
            if (
              !Number.isFinite(interpScratch[0]!) ||
              !Number.isFinite(interpScratch[1]!) ||
              !Number.isFinite(interpScratch[2]!) ||
              !Number.isFinite(interpScratch[3]!) ||
              !Number.isFinite(interpScratch[4]!) ||
              !Number.isFinite(interpScratch[5]!) ||
              !Number.isFinite(interpScratch[6]!)
            ) {
              allFinite = false;
            }
          }
          interpFrames++;
        }
      }, 16);
    });

    ws.on("message", (data, isBinary) => {
      if (!isBinary) return;
      handleIncomingPacket(data);
      if (targetTicks > 0 && snapshotsReceived >= targetTicks && !closed) {
        closed = true;
        cleanup();
        ws.close(1000, "ticks reached");
      }
    });

    ws.on("error", (err) => {
      finish(`WebSocket error: ${err.message}`);
    });

    ws.on("close", () => {
      connected = false;
      closed = true;
      finish(null);
    });
  });

  // Render minimap PNG (+ 64x64 thumbnail via `@ferrits/stb_image`) and optionally write to disk.
  const minimapPngBytes = exportMinimap(minimapPath);

  initialPos.clear();

  const avgRaw = snapshotsReceived > 0 ? totalRawBytes / snapshotsReceived : 0;
  const avgCmp = snapshotsReceived > 0 ? totalCompressedBytes / snapshotsReceived : 0;
  const ratio = avgRaw > 0 ? avgCmp / avgRaw : 1;
  const avgRttMs = pongsReceived > 0 ? totalRttMs / pongsReceived : 0;

  if (myPlayerId <= 0) {
    throw new Error(`Client ${playerName} never received MSG_WELCOME`);
  }
  if (snapshotsReceived < targetTicks) {
    throw new Error(
      `Client ${playerName} received only ${snapshotsReceived}/${targetTicks} snapshots`,
    );
  }
  if (lastBodyCount < 24) {
    throw new Error(`Client ${playerName} expected >= 24 bodies, got ${lastBodyCount}`);
  }
  if (!allFinite) {
    throw new Error(`Client ${playerName} observed non-finite transform values`);
  }
  if (maxDisplacement <= 0.5) {
    throw new Error(
      `Client ${playerName} observed insufficient physics motion (maxDisp=${maxDisplacement})`,
    );
  }
  if (ratio >= 0.85) {
    throw new Error(
      `Client ${playerName} LZ4 compression ratio too high (${ratio.toFixed(3)} >= 0.85)`,
    );
  }
  if (pongsReceived < 2) {
    throw new Error(
      `Client ${playerName} received too few RTT pongs (${pongsReceived} < 2, sent=${pingsSent})`,
    );
  }
  if (interpFrames <= 0) {
    throw new Error(`Client ${playerName} computed 0 interpolated frames`);
  }
  if (minimapPngBytes <= 400) {
    throw new Error(`Client ${playerName} minimap PNG too small (${minimapPngBytes} bytes)`);
  }

  console.log(
    `CLIENT_OK name=${playerName} playerId=${myPlayerId} snapshots=${snapshotsReceived} bodies=${lastBodyCount} players=${lastPlayerCount} maxDisp=${maxDisplacement.toFixed(3)} rawAvg=${avgRaw.toFixed(1)} cmpAvg=${avgCmp.toFixed(1)} ratio=${ratio.toFixed(3)} pings=${pongsReceived} rttMs=${avgRttMs.toFixed(2)} interp=${interpFrames} minimapPng=${minimapPngBytes}`,
  );
}

const CRATE_PALETTE: Color[] = [
  ORANGE,
  GOLD,
  LIME,
  SKYBLUE,
  PURPLE,
  RED,
  GREEN,
  BLUE,
];

function crateColor(id: number): Color {
  return CRATE_PALETTE[id % CRATE_PALETTE.length]!;
}

function formatScoreboard(snap: SnapshotBuffer): string {
  if (snap.playerCount === 0) return "none";
  const parts: string[] = [];
  const limit = snap.playerCount < 6 ? snap.playerCount : 6;
  for (let i = 0; i < limit; i++) {
    parts.push(`P${snap.scorePlayerId(i)}:${snap.scoreValue(i)}`);
  }
  return parts.join("  ");
}

async function runInteractive(): Promise<void> {
  const W = 1280;
  const H = 720;

  const ws = new WebSocket(serverUrl);
  let lastPingSentMs = 0;
  let lastMinimapBanner = "";

  ws.on("open", () => {
    connected = true;
    lastPingSentMs = performance.now();
    sendPing(ws);
  });
  ws.on("message", (data, isBinary) => {
    if (!isBinary) return;
    handleIncomingPacket(data);
  });
  ws.on("close", () => {
    connected = false;
    closed = true;
  });
  ws.on("error", () => {
    connected = false;
  });

  window.open(W, H, `ferrits 3D Physics Arena — ${playerName}`, {
    msaa: true,
    resizable: true,
    fps: 60,
  });

  let orbitYaw = 0.65;
  const camTarget = new Vector3(0, 1.0, 0);
  const zeroVec = new Vector3(0, 0, 0);
  const camera = Camera3D.lookingAt(new Vector3(0, 13, 21), camTarget, 45);
  const skyColor = new Color(24, 30, 46, 255);
  const floorColor = new Color(46, 54, 70, 255);
  const wallColor = new Color(74, 88, 112, 255);
  const hudBg = new Color(12, 16, 26, 215);

  await frame((dt) => {
    if (input.down(Key.Q)) orbitYaw -= 1.6 * dt;
    if (input.down(Key.E)) orbitYaw += 1.6 * dt;

    // Sample WASD + Arrows + Space + F/Shift and send input packet to server.
    const rawX = input.axis(Key.A, Key.D) + input.axis(Key.Left, Key.Right);
    const rawZ = input.axis(Key.W, Key.S) + input.axis(Key.Up, Key.Down);
    const cosY = Math.cos(orbitYaw);
    const sinY = Math.sin(orbitYaw);
    const moveX = rawX * cosY - rawZ * sinY;
    const moveZ = rawX * sinY + rawZ * cosY;

    let buttons = 0;
    if (input.pressed(Key.Space)) buttons |= BTN_JUMP;
    if (input.pressed(Key.F) || input.pressed(Key.LeftShift)) buttons |= BTN_IMPULSE;

    if (input.pressed(Key.M) && hasCurrSnap) {
      const outFile = minimapPath !== "" ? minimapPath : "arena3d_minimap.png";
      const bytes = exportMinimap(outFile);
      lastMinimapBanner = `Saved ${outFile} (${bytes} B)`;
    }

    const nowMs = performance.now();
    if (connected && ws.readyState === WebSocket.OPEN) {
      inputSeq++;
      encodeInputInto(inputBuf, inputSeq, buttons, moveX, moveZ, orbitYaw);
      ws.send(inputBuf);
      if (nowMs - lastPingSentMs >= 500) {
        lastPingSentMs = nowMs;
        sendPing(ws);
      }
    }

    const alpha = hasPrevSnap ? clamp((nowMs - currSnapTimeMs) / TICK_MS, 0, 1) : 1.0;

    // Track our player sphere smoothly using interpolated coordinates.
    let focusX = 0;
    let focusY = 1.0;
    let focusZ = 0;
    if (hasCurrSnap) {
      for (let i = 0; i < currSnap.bodyCount; i++) {
        if (currSnap.bodyId(i) === myBodyId) {
          interpolateBody(prevSnap, currSnap, i, alpha, interpScratch);
          focusX = interpScratch[0]!;
          focusY = Math.max(0.8, interpScratch[1]!);
          focusZ = interpScratch[2]!;
          break;
        }
      }
    }

    const camDist = 20.0;
    const camHeight = 11.5;
    camera.target = new Vector3(focusX, focusY, focusZ);
    camera.position = new Vector3(
      focusX + Math.sin(orbitYaw) * camDist,
      focusY + camHeight,
      focusZ + Math.cos(orbitYaw) * camDist,
    );

    draw.clear(skyColor);

    camera.view(() => {
      const span = arenaHalf * 2;
      const wallSpan = WALL_HALF_SPAN * 2;
      const wallY = WALL_HEIGHT * 0.5;
      draw3d.plane(new Vector3(0, -0.01, 0), new Vector2(span, span), floorColor);
      draw3d.grid(span, 1.0);

      // Arena perimeter guard walls (matching sim.ts corner knock-off drop zones).
      const edge = arenaHalf + 0.5;
      draw3d.cube(new Vector3(0, wallY, -edge), wallSpan, WALL_HEIGHT, 1.0, wallColor);
      draw3d.cubeWires(new Vector3(0, wallY, -edge), wallSpan, WALL_HEIGHT, 1.0, DARKGRAY);
      draw3d.cube(new Vector3(0, wallY, edge), wallSpan, WALL_HEIGHT, 1.0, wallColor);
      draw3d.cubeWires(new Vector3(0, wallY, edge), wallSpan, WALL_HEIGHT, 1.0, DARKGRAY);
      draw3d.cube(new Vector3(-edge, wallY, 0), 1.0, WALL_HEIGHT, wallSpan, wallColor);
      draw3d.cubeWires(new Vector3(-edge, wallY, 0), 1.0, WALL_HEIGHT, wallSpan, DARKGRAY);
      draw3d.cube(new Vector3(edge, wallY, 0), 1.0, WALL_HEIGHT, wallSpan, wallColor);
      draw3d.cubeWires(new Vector3(edge, wallY, 0), 1.0, WALL_HEIGHT, wallSpan, DARKGRAY);

      // Render dynamic crates & player spheres with interpolated positions + quaternions.
      if (hasCurrSnap) {
        if (hasPrevSnap) interpFrames++;
        for (let i = 0; i < currSnap.bodyCount; i++) {
          const id = currSnap.bodyId(i);
          const kind = currSnap.bodyKind(i);
          interpolateBody(prevSnap, currSnap, i, alpha, interpScratch);
          const pos = new Vector3(interpScratch[0]!, interpScratch[1]!, interpScratch[2]!);
          if (kind === BODY_KIND_CRATE) {
            const qx = interpScratch[3]!;
            const qy = interpScratch[4]!;
            const qz = interpScratch[5]!;
            const qw = clamp(interpScratch[6]!, -1, 1);
            const sinHalf = Math.sqrt(Math.max(0, 1 - qw * qw));
            const col = crateColor(id);
            gl.push(() => {
              gl.translate(pos);
              if (sinHalf > 1e-4) {
                const deg = 2 * Math.acos(qw) * (180 / Math.PI);
                gl.rotate(deg, new Vector3(qx / sinHalf, qy / sinHalf, qz / sinHalf));
              }
              draw3d.cube(zeroVec, 1.0, 1.0, 1.0, col);
              draw3d.cubeWires(zeroVec, 1.0, 1.0, 1.0, BLACK);
            });
          } else if (kind === BODY_KIND_PLAYER) {
            const isMe = id === myBodyId;
            const col = isMe ? SKYBLUE : MAGENTA;
            draw3d.sphere(pos, 0.6, col, 14, 14);
            draw3d.sphereWires(pos, 0.62, isMe ? WHITE : DARKBLUE, 10, 10);
          }
        }
      }
    });

    // 2D HUD overlay
    draw.rect(new Rectangle(14, 14, 540, 166), hudBg, { rounded: 0.12 });
    draw.text(
      "ferrits 3D Physics Arena (@ferrits/box3d + lz4 + stb_image + raylib)",
      new Vector2(26, 24),
      { size: 15, color: GOLD },
    );
    const statusText = connected ? `CONNECTED (P#${myPlayerId})` : "CONNECTING...";
    draw.text(
      `Status: ${statusText}   Tick: ${lastTick}   Players: ${lastPlayerCount}   Bodies: ${lastBodyCount}`,
      new Vector2(26, 50),
      { size: 15, color: WHITE },
    );
    const rttStr = pongsReceived > 0 ? `${lastRttMs.toFixed(1)} ms` : "--";
    const scoresStr = formatScoreboard(currSnap);
    draw.text(
      `RTT: ${rttStr} (${pongsReceived} pings)   Scores: ${scoresStr}`,
      new Vector2(26, 76),
      { size: 15, color: SKYBLUE },
    );
    const pct = lastRawBytes > 0 ? (lastCompressedBytes * 100) / lastRawBytes : 0;
    draw.text(
      `LZ4 Snapshot: ${lastRawBytes} B raw -> ${lastCompressedBytes} B wire (${pct.toFixed(1)}%)`,
      new Vector2(26, 102),
      { size: 15, color: LIME },
    );
    draw.text(
      lastMinimapBanner !== ""
        ? lastMinimapBanner
        : "WASD Move | SPACE Jump | F/Shift Blast | Q/E Orbit | M Minimap | ESC Quit",
      new Vector2(26, 132),
      { size: 14, color: LIGHTGRAY },
    );
    draw.fps(new Vector2(window.width - 96, 18));

    if (window.shouldClose || (targetTicks > 0 && snapshotsReceived >= targetTicks)) {
      window.close();
    }
  });

  if (minimapPath !== "" && hasCurrSnap) {
    exportMinimap(minimapPath);
  }
  if (!closed && ws.readyState === WebSocket.OPEN) {
    ws.close(1000, "window closed");
  }
  initialPos.clear();
}

if (headless) {
  await runHeadless();
} else {
  await runInteractive();
}

export {};
