// Browser client (`--target wasm32-browser`) for the Multiplayer 3D Physics Arena.
//
// Runs the exact same `@tsllvm/box3d` 3D physics simulation (client-side
// prediction), `@tsllvm/lz4` binary snapshot codec (`protocol.ts`), and
// standard browser `WebSocket` (`binaryType = "arraybuffer"`).
//
// Build:
//   ./target/release/tsllvm build --release --target wasm32-browser \
//     examples/arena3d/browser_client.ts -o /tmp/arena3d_web

import {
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
import { ArenaWorld } from "./sim.ts";

// 1. Local `@tsllvm/box3d` client-side prediction + `@tsllvm/lz4` snapshot codec verification.
const localWorld = new ArenaWorld();
const localPlayerId = 1;
localWorld.addPlayer(localPlayerId);

const txSnap = new SnapshotBuffer();
const rxSnap = new SnapshotBuffer();

let totalRaw = 0;
let totalCmp = 0;
let initialCrateY = 0;
let finalCrateY = 0;

for (let tick = 0; tick < 30; tick++) {
  const jump = tick === 5;
  const impulse = tick === 12;
  localWorld.applyInput(localPlayerId, Math.cos(tick * 0.2), Math.sin(tick * 0.2), jump, impulse);
  localWorld.step(1 / 60);

  const wirePacket = localWorld.packSnapshot(txSnap);
  totalRaw += txSnap.rawBytes;
  totalCmp += txSnap.compressedBytes;

  if (!rxSnap.decodePacket(wirePacket)) {
    throw new Error("Browser LZ4 snapshot decode failed at tick " + tick);
  }
  if (tick === 0) {
    initialCrateY = rxSnap.bodyPy(0);
  }
  finalCrateY = rxSnap.bodyPy(0);
}

localWorld.destroy();

const avgRaw = totalRaw / 30;
const avgCmp = totalCmp / 30;
const ratio = avgCmp / avgRaw;

console.log(
  `BROWSER_SIM_OK bodies=${rxSnap.bodyCount} crateY=${initialCrateY.toFixed(3)}->${finalCrateY.toFixed(3)} rawAvg=${avgRaw.toFixed(1)} cmpAvg=${avgCmp.toFixed(1)} ratio=${ratio.toFixed(3)}`,
);

// 2. Optional live WebSocket connection when a server URL is provided via argv.
const wsUrl = process.argv[2] ?? "";
if (wsUrl.startsWith("ws://") || wsUrl.startsWith("wss://")) {
  await new Promise<void>((resolve, reject) => {
    const ws = new WebSocket(wsUrl);
    ws.binaryType = "arraybuffer";
    const inputBuf = new Uint8Array(INPUT_PACKET_BYTES);
    let seq = 0;
    let welcomeId = 0;
    let snapshots = 0;

    ws.addEventListener("open", () => {
      seq++;
      encodeInputInto(inputBuf, seq, BTN_JUMP, 1.0, 0.0, 0.0);
      ws.send(inputBuf);
    });

    ws.addEventListener("message", (ev) => {
      const data = ev.data;
      if (!(data instanceof ArrayBuffer)) return;
      const bytes = new Uint8Array(data);
      const kind = packetType(bytes);
      if (kind === MSG_WELCOME) {
        const info = decodeWelcome(bytes);
        if (info !== null) welcomeId = info.playerId;
      } else if (kind === MSG_SNAPSHOT) {
        if (rxSnap.decodePacket(bytes)) {
          snapshots++;
          seq++;
          encodeInputInto(inputBuf, seq, snapshots === 4 ? BTN_IMPULSE : 0, 0.5, -0.5, 0.0);
          if (ws.readyState === WebSocket.OPEN) {
            ws.send(inputBuf);
          }
          if (snapshots >= 10) {
            ws.close(1000, "browser done");
          }
        }
      }
    });

    ws.addEventListener("error", () => {
      reject(new Error("Browser WebSocket error"));
    });

    ws.addEventListener("close", () => {
      console.log(`BROWSER_WS_OK playerId=${welcomeId} snapshots=${snapshots}`);
      resolve();
    });
  });
}

export {};
