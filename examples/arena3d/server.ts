// Authoritative 60 Hz 3D physics server for the Multiplayer 3D Physics Arena.
//
// Combines:
//   - `@ferrits/box3d` (`ArenaWorld`) for 3D rigid-body physics, shockwave knock-offs & respawns
//   - `@ferrits/lz4` (`SnapshotBuffer`) for LZ4-framed binary world snapshots + player scores
//   - `ws` (`WebSocketServer` + room `publish("arena", packet)`) for single-frame broadcast
//   - `MSG_PING`/`MSG_PONG` 9-byte echo for live client RTT measurement
//
// CLI flags:
//   --port=<N>       TCP port to bind (default: 8765, 0 = ephemeral)
//   --max-ticks=<N>  Auto-stop cleanly after N ticks (default: 0 = run forever)
//   --hz=<N>         Simulation tick rate in Hz (default: 60)

import { WebSocketServer } from "ws";
import {
  BTN_IMPULSE,
  BTN_JUMP,
  InputState,
  MSG_INPUT,
  MSG_PING,
  PING_PACKET_BYTES,
  SnapshotBuffer,
  decodeInputInto,
  decodePing,
  encodePongInto,
  encodeWelcome,
  packetType,
} from "./protocol.ts";
import { ARENA_HALF, ArenaWorld } from "./sim.ts";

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

const port = parseIntFlag("--port=", 8765);
const maxTicks = parseIntFlag("--max-ticks=", 0);
const tickHz = Math.max(10, parseIntFlag("--hz=", 60));
const stepDt = 1 / 60;
const intervalMs = Math.max(1, Math.round(1000 / tickHz));

const world = new ArenaWorld();
const snapBuf = new SnapshotBuffer();
const pendingInputs = new Map<number, InputState>();
const decodeScratch: InputState = { seq: 0, buttons: 0, moveX: 0, moveZ: 0, yaw: 0 };
const pongBuf = new Uint8Array(PING_PACKET_BYTES);

let nextPlayerId = 1;
let maxPlayers = 0;
let totalRawBytes = 0;
let totalCompressedBytes = 0;
let totalSnapshots = 0;
let totalPings = 0;
let shuttingDown = false;
let tickTimer: ReturnType<typeof setInterval> | null = null;

const wss = new WebSocketServer({
  port,
  host: "127.0.0.1",
  path: "/arena",
});

wss.on("connection", (sock) => {
  if (shuttingDown) {
    sock.close(1001, "shutting down");
    return;
  }

  const playerId = nextPlayerId++;
  const bodyId = world.addPlayer(playerId);
  if (world.playerCount > maxPlayers) {
    maxPlayers = world.playerCount;
  }

  pendingInputs.set(playerId, { seq: 0, buttons: 0, moveX: 0, moveZ: 0, yaw: 0 });
  sock.subscribe("arena");
  sock.send(encodeWelcome(playerId, bodyId, ARENA_HALF));

  sock.on("message", (data, isBinary) => {
    if (!isBinary || shuttingDown) return;
    const kind = packetType(data);
    if (kind === MSG_PING) {
      const clientTimeMs = decodePing(data);
      if (Number.isFinite(clientTimeMs)) {
        totalPings++;
        encodePongInto(pongBuf, clientTimeMs);
        sock.send(pongBuf);
      }
      return;
    }
    if (kind !== MSG_INPUT) return;
    if (!decodeInputInto(data, decodeScratch)) return;
    const state = pendingInputs.get(playerId);
    if (state !== undefined) {
      state.seq = decodeScratch.seq;
      state.buttons |= decodeScratch.buttons;
      state.moveX = decodeScratch.moveX;
      state.moveZ = decodeScratch.moveZ;
      state.yaw = decodeScratch.yaw;
    }
  });

  sock.on("close", () => {
    pendingInputs.delete(playerId);
    world.removePlayer(playerId);
  });

  sock.on("error", () => {});
});

function shutdown(): void {
  if (shuttingDown) return;
  shuttingDown = true;

  if (tickTimer !== null) {
    clearInterval(tickTimer);
    tickTimer = null;
  }

  for (const client of wss.clients) {
    client.close(1000, "server shutdown");
  }

  pendingInputs.clear();
  const ticks = world.tick;
  const respawns = world.totalRespawns;
  const points = world.totalPoints;
  world.destroy();

  const avgRaw = totalSnapshots > 0 ? totalRawBytes / totalSnapshots : 0;
  const avgCmp = totalSnapshots > 0 ? totalCompressedBytes / totalSnapshots : 0;
  const ratio = avgRaw > 0 ? avgCmp / avgRaw : 1;
  console.log(
    `SERVER_DONE ticks=${ticks} maxPlayers=${maxPlayers} rawAvg=${avgRaw.toFixed(1)} cmpAvg=${avgCmp.toFixed(1)} ratio=${ratio.toFixed(3)} pings=${totalPings} respawns=${respawns} points=${points}`,
  );

  void wss.close();
}

wss.on("listening", () => {
  const actualPort = wss.address().port;
  console.log(`READY ${actualPort}`);

  tickTimer = setInterval(() => {
    if (shuttingDown) return;

    // Apply latest input for every connected player.
    pendingInputs.forEach((input, playerId) => {
      const jump = (input.buttons & BTN_JUMP) !== 0;
      const impulse = (input.buttons & BTN_IMPULSE) !== 0;
      world.applyInput(playerId, input.moveX, input.moveZ, jump, impulse);
      // Edge-triggered actions are consumed once per tick.
      input.buttons = 0;
    });

    world.step(stepDt);

    // Pack and LZ4-compress the world snapshot once, then broadcast to the room.
    const packet = world.packSnapshot(snapBuf);
    totalRawBytes += snapBuf.rawBytes;
    totalCompressedBytes += snapBuf.compressedBytes;
    totalSnapshots++;

    if (wss.clients.size > 0) {
      wss.publish("arena", packet);
    }

    if (maxTicks > 0 && world.tick >= maxTicks) {
      shutdown();
    }
  }, intervalMs);
});

wss.on("error", (err) => {
  console.error("Server error:", err.message);
  shutdown();
});

export {};
