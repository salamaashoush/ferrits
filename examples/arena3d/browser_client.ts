// Browser client (`--target wasm32-browser`) for the Multiplayer 3D Physics Arena.
//
// Combines ALL browser-compatible first-class native packages in one WASM binary:
//   - `@ferrits/box3d`     — 3D rigid-body physics (client-side prediction)
//   - `@ferrits/lz4`       — LZ4-framed binary snapshot codec (`protocol.ts`)
//   - `@ferrits/stb_image` — PNG encode + header `info` + `decodeRGBA` + `resizeRGBA`
//   - `ferrits:dom`        — live browser DOM isometric/minimap viewport & telemetry HUD
//   - Browser `WebSocket` — optional live multiplayer connection (`binaryType = "arraybuffer"`)
//
// Build & run in headless Chrome:
//   ./target/release/ferrits run --release --target wasm32-browser examples/arena3d/browser_client.ts

import { document, HTMLImageElement, HTMLPreElement } from "ferrits:dom";
import { decodeRGBA, encodePNG, info, resizeRGBA } from "../../packages/stb_image/src/index.ts";
import {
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
import {
  ISO_HEIGHT,
  ISO_WIDTH,
  MINIMAP_SIZE,
  MINIMAP_THUMB_SIZE,
  encodeBase64,
  renderIsometricPNG,
  renderMinimapRGBA,
} from "./minimap.ts";
import { ArenaWorld } from "./sim.ts";

function hasPngSignature(bytes: Uint8Array): boolean {
  return (
    bytes.length >= 8 &&
    bytes[0] === 0x89 &&
    bytes[1] === 0x50 &&
    bytes[2] === 0x4e &&
    bytes[3] === 0x47 &&
    bytes[4] === 0x0d &&
    bytes[5] === 0x0a &&
    bytes[6] === 0x1a &&
    bytes[7] === 0x0a
  );
}

// 1. Local `@ferrits/box3d` client-side prediction + `@ferrits/lz4` snapshot codec verification.
const localWorld = new ArenaWorld();
const localPlayerId = 1;
const localBodyId = localWorld.addPlayer(localPlayerId);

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

// 2. `@ferrits/stb_image` full encode -> info -> decodeRGBA -> resizeRGBA roundtrip right inside WASM.
const minimapRgba = new Uint8Array(MINIMAP_SIZE * MINIMAP_SIZE * 4);
renderMinimapRGBA(rxSnap, minimapRgba, MINIMAP_SIZE, localBodyId);

const minimapPng = encodePNG(minimapRgba, MINIMAP_SIZE, MINIMAP_SIZE, 4);
if (!hasPngSignature(minimapPng) || minimapPng.length <= 400) {
  throw new Error("Browser stb_image encodePNG produced invalid PNG (" + minimapPng.length + " B)");
}

const header = info(minimapPng);
if (header.width !== MINIMAP_SIZE || header.height !== MINIMAP_SIZE || header.channels !== 4) {
  throw new Error(
    `Browser stb_image info mismatch: ${header.width}x${header.height}x${header.channels}`,
  );
}

const decoded = decodeRGBA(minimapPng);
if (
  decoded.width !== MINIMAP_SIZE ||
  decoded.height !== MINIMAP_SIZE ||
  decoded.pixels.length !== minimapRgba.length
) {
  throw new Error("Browser stb_image decodeRGBA dimension mismatch");
}
for (let i = 0; i < minimapRgba.length; i += 64) {
  if (decoded.pixels[i] !== minimapRgba[i]) {
    throw new Error("Browser stb_image lossless PNG roundtrip mismatch at byte " + i);
  }
}

const thumbRgba = resizeRGBA(
  decoded.pixels,
  MINIMAP_SIZE,
  MINIMAP_SIZE,
  MINIMAP_THUMB_SIZE,
  MINIMAP_THUMB_SIZE,
);
if (thumbRgba.length !== MINIMAP_THUMB_SIZE * MINIMAP_THUMB_SIZE * 4) {
  throw new Error("Browser stb_image resizeRGBA byte length mismatch");
}
const thumbPng = encodePNG(thumbRgba, MINIMAP_THUMB_SIZE, MINIMAP_THUMB_SIZE, 4);
if (!hasPngSignature(thumbPng) || thumbPng.length <= 100) {
  throw new Error("Browser stb_image thumbnail PNG invalid (" + thumbPng.length + " B)");
}

const isoPng = renderIsometricPNG(rxSnap, localBodyId);
if (!hasPngSignature(isoPng) || isoPng.length <= 400) {
  throw new Error("Browser isometric PNG invalid (" + isoPng.length + " B)");
}

// 3. Render live isometric + top-down minimap viewport & telemetry HUD into the browser DOM.
let isoImg: HTMLImageElement | null = null;
let minimapImg: HTMLImageElement | null = null;
let hudPre: HTMLPreElement | null = null;
let domOk = "none";

const body = document.body;
if (body !== null) {
  body.setAttribute(
    "style",
    "margin:0;padding:16px;background:#0e121e;color:#e6edf7;font-family:monospace;",
  );

  const root = document.createElement("div");
  root.id = "arena3d-root";
  root.setAttribute("style", "display:flex;flex-direction:column;gap:12px;max-width:640px;");

  const heading = document.createElement("h2");
  heading.textContent = "ferrits 3D Physics Arena (WASM: box3d + lz4 + stb_image + dom)";
  heading.setAttribute("style", "margin:0;color:#ffcb00;font-size:16px;");
  root.appendChild(heading);

  const row = document.createElement("div");
  row.setAttribute("style", "display:flex;gap:12px;align-items:flex-start;flex-wrap:wrap;");

  isoImg = document.createElement("img");
  isoImg.id = "arena3d-iso";
  isoImg.alt = "Arena3D Isometric View";
  isoImg.width = ISO_WIDTH;
  isoImg.height = ISO_HEIGHT;
  isoImg.setAttribute("style", "border:1px solid #3a4660;image-rendering:pixelated;");
  isoImg.src = "data:image/png;base64," + encodeBase64(isoPng);
  row.appendChild(isoImg);

  minimapImg = document.createElement("img");
  minimapImg.id = "arena3d-minimap";
  minimapImg.alt = "Arena3D Top-Down Minimap";
  minimapImg.width = MINIMAP_SIZE;
  minimapImg.height = MINIMAP_SIZE;
  minimapImg.setAttribute("style", "border:1px solid #3a4660;image-rendering:pixelated;");
  minimapImg.src = "data:image/png;base64," + encodeBase64(minimapPng);
  row.appendChild(minimapImg);

  const thumbImg = document.createElement("img");
  thumbImg.id = "arena3d-thumb";
  thumbImg.alt = "Arena3D 64x64 Thumbnail";
  thumbImg.width = MINIMAP_THUMB_SIZE;
  thumbImg.height = MINIMAP_THUMB_SIZE;
  thumbImg.setAttribute("style", "border:1px solid #3a4660;");
  thumbImg.src = "data:image/png;base64," + encodeBase64(thumbPng);
  row.appendChild(thumbImg);

  root.appendChild(row);

  hudPre = document.createElement("pre");
  hudPre.id = "arena3d-hud";
  hudPre.setAttribute(
    "style",
    "margin:0;padding:10px;background:#161d2f;border:1px solid #2b3650;font-size:12px;",
  );
  hudPre.textContent =
    `Tick: ${rxSnap.tick} | Bodies: ${rxSnap.bodyCount} | Players: ${rxSnap.playerCount}\n` +
    `LZ4: ${avgRaw.toFixed(1)} B raw -> ${avgCmp.toFixed(1)} B wire (${(ratio * 100).toFixed(1)}%)\n` +
    `PNG: iso=${isoPng.length} B | minimap128=${minimapPng.length} B | thumb64=${thumbPng.length} B`;
  root.appendChild(hudPre);

  body.appendChild(root);
  if (document.getElementById("arena3d-root") !== null && minimapImg.width === MINIMAP_SIZE) {
    domOk = "ok";
  }
}

console.log(
  `BROWSER_SIM_OK bodies=${rxSnap.bodyCount} crateY=${initialCrateY.toFixed(3)}->${finalCrateY.toFixed(3)} rawAvg=${avgRaw.toFixed(1)} cmpAvg=${avgCmp.toFixed(1)} ratio=${ratio.toFixed(3)} stbPng=${minimapPng.length} thumbPng=${thumbPng.length} isoPng=${isoPng.length} dom=${domOk}`,
);

// 4. Optional live WebSocket connection when a server URL is provided via argv.
const wsUrl = process.argv[2] ?? "";
if (wsUrl.startsWith("ws://") || wsUrl.startsWith("wss://")) {
  await new Promise<void>((resolve, reject) => {
    const ws = new WebSocket(wsUrl);
    ws.binaryType = "arraybuffer";
    const inputBuf = new Uint8Array(INPUT_PACKET_BYTES);
    const pingBuf = new Uint8Array(PING_PACKET_BYTES);
    let seq = 0;
    let welcomeId = 0;
    let welcomeBodyId = 0;
    let snapshots = 0;
    let pongs = 0;
    let lastRttMs = 0;

    ws.addEventListener("open", () => {
      encodePingInto(pingBuf, performance.now());
      ws.send(pingBuf);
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
        const winfo = decodeWelcome(bytes);
        if (winfo !== null) {
          welcomeId = winfo.playerId;
          welcomeBodyId = winfo.bodyId;
        }
      } else if (kind === MSG_PONG) {
        const sent = decodePong(bytes);
        if (Number.isFinite(sent)) {
          lastRttMs = Math.max(0, performance.now() - sent);
          pongs++;
        }
      } else if (kind === MSG_SNAPSHOT) {
        if (rxSnap.decodePacket(bytes)) {
          snapshots++;
          if (isoImg !== null && minimapImg !== null && hudPre !== null) {
            renderMinimapRGBA(rxSnap, minimapRgba, MINIMAP_SIZE, welcomeBodyId);
            const liveMapPng = encodePNG(minimapRgba, MINIMAP_SIZE, MINIMAP_SIZE, 4);
            const liveIsoPng = renderIsometricPNG(rxSnap, welcomeBodyId);
            isoImg.src = "data:image/png;base64," + encodeBase64(liveIsoPng);
            minimapImg.src = "data:image/png;base64," + encodeBase64(liveMapPng);
            hudPre.textContent =
              `LIVE P#${welcomeId} | Tick: ${rxSnap.tick} | Bodies: ${rxSnap.bodyCount} | RTT: ${lastRttMs.toFixed(1)} ms`;
          }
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
      console.log(`BROWSER_WS_OK playerId=${welcomeId} snapshots=${snapshots} pongs=${pongs}`);
      resolve();
    });
  });
}

export {};
