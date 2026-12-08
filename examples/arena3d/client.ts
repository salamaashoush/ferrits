// Desktop 3D client (`@tsllvm/raylib`) + automated `--headless` E2E client
// for the Multiplayer 3D Physics Arena.
//
// Interactive mode (default):
//   ./arena3d_client --url=ws://127.0.0.1:8765/arena --name=alice
//   Controls: WASD / Arrows move | SPACE jump | F / Shift shockwave | Q/E orbit camera | ESC quit
//
// Headless E2E mode (no display/GL required, compatible with `--release --rc-check`):
//   ./arena3d_client --headless --url=ws://127.0.0.1:<port>/arena --ticks=40 --name=p1

import { Camera3D, Key, draw, draw3d, frame, input, window } from "../../packages/raylib/index.ts";
import { Rectangle, Vector2, Vector3 } from "@tsllvm/math/linear";
import {
  BLACK,
  BLUE,
  Color,
  DARKBLUE,
  DARKGRAY,
  GOLD,
  GRAY,
  GREEN,
  LIGHTGRAY,
  LIME,
  MAGENTA,
  ORANGE,
  PURPLE,
  RED,
  SKYBLUE,
  WHITE,
} from "@tsllvm/math/colors";
import {
  BODY_KIND_CRATE,
  BODY_KIND_PLAYER,
  BTN_IMPULSE,
  BTN_JUMP,
  INPUT_PACKET_BYTES,
  MSG_SNAPSHOT,
  MSG_WELCOME,
  SnapshotBuffer,
  decodeWelcome,
  encodeInputInto,
  packetType,
} from "./protocol.ts";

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
const headless = hasFlag("--headless");
const targetTicks = parseIntFlag("--ticks=", headless ? 40 : 0);

const snap = new SnapshotBuffer();
const inputBuf = new Uint8Array(INPUT_PACKET_BYTES);

let myPlayerId = 0;
let myBodyId = 0;
let arenaHalf = 12;
let connected = false;
let closed = false;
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

// Record initial body positions on the first snapshot so headless E2E mode
// can verify bodies actually moved under gravity + player impulses.
const initialPos = new Map<number, number[]>();

function trackSnapshotStats(): void {
  snapshotsReceived++;
  totalRawBytes += snap.rawBytes;
  totalCompressedBytes += snap.compressedBytes;
  lastTick = snap.tick;
  lastBodyCount = snap.bodyCount;
  lastPlayerCount = snap.playerCount;
  lastRawBytes = snap.rawBytes;
  lastCompressedBytes = snap.compressedBytes;

  for (let i = 0; i < snap.bodyCount; i++) {
    const id = snap.bodyId(i);
    const px = snap.bodyPx(i);
    const py = snap.bodyPy(i);
    const pz = snap.bodyPz(i);
    const qx = snap.bodyQx(i);
    const qy = snap.bodyQy(i);
    const qz = snap.bodyQz(i);
    const qw = snap.bodyQw(i);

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
  if (kind === MSG_SNAPSHOT) {
    if (snap.decodePacket(data)) {
      trackSnapshotStats();
    }
  }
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

  initialPos.clear();

  const avgRaw = snapshotsReceived > 0 ? totalRawBytes / snapshotsReceived : 0;
  const avgCmp = snapshotsReceived > 0 ? totalCompressedBytes / snapshotsReceived : 0;
  const ratio = avgRaw > 0 ? avgCmp / avgRaw : 1;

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
  if (maxDisplacement <= 0.05) {
    throw new Error(
      `Client ${playerName} observed insufficient physics motion (maxDisp=${maxDisplacement})`,
    );
  }
  if (ratio >= 0.85) {
    throw new Error(
      `Client ${playerName} LZ4 compression ratio too high (${ratio.toFixed(3)} >= 0.85)`,
    );
  }

  console.log(
    `CLIENT_OK name=${playerName} playerId=${myPlayerId} snapshots=${snapshotsReceived} bodies=${lastBodyCount} players=${lastPlayerCount} maxDisp=${maxDisplacement.toFixed(3)} rawAvg=${avgRaw.toFixed(1)} cmpAvg=${avgCmp.toFixed(1)} ratio=${ratio.toFixed(3)}`,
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

async function runInteractive(): Promise<void> {
  const W = 1280;
  const H = 720;

  const ws = new WebSocket(serverUrl);
  ws.on("open", () => {
    connected = true;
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

  window.open(W, H, `tsllvm 3D Physics Arena — ${playerName}`, {
    msaa: true,
    resizable: true,
    fps: 60,
  });

  let orbitYaw = 0.65;
  const camTarget = new Vector3(0, 1.0, 0);
  const camera = Camera3D.lookingAt(new Vector3(0, 13, 21), camTarget, 45);
  const skyColor = new Color(24, 30, 46, 255);
  const floorColor = new Color(46, 54, 70, 255);
  const wallColor = new Color(74, 88, 112, 255);
  const hudBg = new Color(12, 16, 26, 210);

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

    if (connected && ws.readyState === WebSocket.OPEN) {
      inputSeq++;
      encodeInputInto(inputBuf, inputSeq, buttons, moveX, moveZ, orbitYaw);
      ws.send(inputBuf);
    }

    // Track our player sphere smoothly if present in the snapshot.
    let focusX = 0;
    let focusY = 1.0;
    let focusZ = 0;
    for (let i = 0; i < snap.bodyCount; i++) {
      if (snap.bodyId(i) === myBodyId) {
        focusX = snap.bodyPx(i);
        focusY = Math.max(0.8, snap.bodyPy(i));
        focusZ = snap.bodyPz(i);
        break;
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
      draw3d.plane(new Vector3(0, -0.01, 0), new Vector2(span, span), floorColor);
      draw3d.grid(span, 1.0);

      // Arena perimeter walls
      const edge = arenaHalf + 0.5;
      draw3d.cube(new Vector3(0, 1.5, -edge), span + 2, 3.0, 1.0, wallColor);
      draw3d.cubeWires(new Vector3(0, 1.5, -edge), span + 2, 3.0, 1.0, DARKGRAY);
      draw3d.cube(new Vector3(0, 1.5, edge), span + 2, 3.0, 1.0, wallColor);
      draw3d.cubeWires(new Vector3(0, 1.5, edge), span + 2, 3.0, 1.0, DARKGRAY);
      draw3d.cube(new Vector3(-edge, 1.5, 0), 1.0, 3.0, span, wallColor);
      draw3d.cubeWires(new Vector3(-edge, 1.5, 0), 1.0, 3.0, span, DARKGRAY);
      draw3d.cube(new Vector3(edge, 1.5, 0), 1.0, 3.0, span, wallColor);
      draw3d.cubeWires(new Vector3(edge, 1.5, 0), 1.0, 3.0, span, DARKGRAY);

      // Render dynamic crates and player spheres from latest LZ4 snapshot
      for (let i = 0; i < snap.bodyCount; i++) {
        const id = snap.bodyId(i);
        const kind = snap.bodyKind(i);
        const pos = new Vector3(snap.bodyPx(i), snap.bodyPy(i), snap.bodyPz(i));
        if (kind === BODY_KIND_CRATE) {
          draw3d.cube(pos, 1.0, 1.0, 1.0, crateColor(id));
          draw3d.cubeWires(pos, 1.0, 1.0, 1.0, BLACK);
        } else if (kind === BODY_KIND_PLAYER) {
          const isMe = id === myBodyId;
          const col = isMe ? SKYBLUE : MAGENTA;
          draw3d.sphere(pos, 0.6, col, 14, 14);
          draw3d.sphereWires(pos, 0.62, isMe ? WHITE : DARKBLUE, 10, 10);
        }
      }
    });

    // 2D HUD overlay
    draw.rect(new Rectangle(14, 14, 470, 134), hudBg, { rounded: 0.12 });
    draw.text("tsllvm 3D Physics Arena (@tsllvm/box3d + @tsllvm/lz4 + ws)", new Vector2(26, 24), {
      size: 16,
      color: GOLD,
    });
    const statusText = connected ? `CONNECTED (P#${myPlayerId})` : "CONNECTING...";
    draw.text(
      `Status: ${statusText}   Tick: ${lastTick}   Players: ${lastPlayerCount}   Bodies: ${lastBodyCount}`,
      new Vector2(26, 52),
      { size: 16, color: WHITE },
    );
    const pct = lastRawBytes > 0 ? (lastCompressedBytes * 100) / lastRawBytes : 0;
    draw.text(
      `LZ4 Snapshot: ${lastRawBytes} B raw -> ${lastCompressedBytes} B wire (${pct.toFixed(1)}%)`,
      new Vector2(26, 78),
      { size: 16, color: LIME },
    );
    draw.text(
      "WASD Move | SPACE Jump | F/Shift Blast | Q/E Orbit | ESC Quit",
      new Vector2(26, 108),
      { size: 15, color: LIGHTGRAY },
    );
    draw.fps(new Vector2(window.width - 96, 18));

    if (window.shouldClose || (targetTicks > 0 && snapshotsReceived >= targetTicks)) {
      window.close();
    }
  });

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
