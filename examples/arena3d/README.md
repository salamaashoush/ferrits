# Multiplayer 3D Physics Arena (`examples/arena3d/`)

End-to-end flagship demo exercising **all five first-class `ferrits` native & web pillars** together:

- **`@ferrits/box3d`** — authoritative 60 Hz 3D rigid-body physics (`ArenaWorld`: 24×24 m arena floor with corner knock-off drop zones, 4 perimeter guard walls, 36 stacked/scattered dynamic crates, dynamic player spheres, shockwave knock-off scoring, and zero-leak body respawns)
- **`@ferrits/lz4`** — LZ4-framed binary snapshot compression (`compressFrame` / `decompressFrame`) over zero-alloc `Float32Array` + `DataView` snapshot packing (including per-player scores and 7-float transforms)
- **`@ferrits/stb_image`** — pure-TS 128×128 top-down minimap + 256×192 isometric 3D software renderers encoded to PNG via `encodePNG` and downscaled to 64×64 thumbnails via `resizeRGBA` (native + WASM)
- **`@ferrits/raylib`** — interactive 3D desktop client with smooth snapshot interpolation (`lerp` position + shortest-arc quaternion `nlerp`), live RTT & scoreboard HUD, `M` minimap PNG export, and `--headless` automated E2E mode (zero RC leaks under `--release --rc-check`)
- **`ws` (`WebSocketServer` + `WebSocket`) & `--target wasm32-browser`** — room-based single-frame broadcast (`wss.publish("arena", packet)`), 9-byte `MSG_PING`/`MSG_PONG` RTT measurement, 20-byte player input packets, and a `wasm32-browser` client combining `@ferrits/box3d`, `@ferrits/lz4`, `@ferrits/stb_image`, `ferrits:dom`, and browser `WebSocket`

## Files

| File | Purpose |
| --- | --- |
| `protocol.ts` | Binary framing (`MSG_WELCOME`, `MSG_INPUT`, `MSG_SNAPSHOT` with packed scores, 9-byte `MSG_PING`/`MSG_PONG`) + `SnapshotBuffer` (`@ferrits/lz4`) |
| `sim.ts` | Authoritative `ArenaWorld` over `@ferrits/box3d` with knock-off scoring, zero-leak respawn, and zero-alloc `getTransformInto` packing |
| `minimap.ts` | Pure-TS top-down 128×128 minimap & 256×192 isometric RGBA renderers + `@ferrits/stb_image` PNG export & 64×64 `resizeRGBA` thumbnail (zero OS deps) |
| `server.ts` | 60 Hz `WebSocketServer` broadcasting LZ4-compressed snapshots via `wss.publish("arena", ...)` and echoing `MSG_PING` -> `MSG_PONG` |
| `client.ts` | 3D `@ferrits/raylib` client with snapshot interpolation, live RTT/score HUD, `--minimap=<path.png>` export, and `--headless` E2E mode |
| `browser_client.ts` | `wasm32-browser` client combining `@ferrits/box3d`, `@ferrits/lz4`, `@ferrits/stb_image` PNG roundtrip/resize, `ferrits:dom` viewport, and browser `WebSocket` |

## Building & Running

```bash
# 1. Build authoritative server and desktop 3D client (release + Perceus RC check)
./target/release/ferrits build --release --rc-check examples/arena3d/server.ts -o /tmp/arena3d_server
./target/release/ferrits build --release --rc-check examples/arena3d/client.ts -o /tmp/arena3d_client

# 2. Start the server
/tmp/arena3d_server --port=8765

# 3. Launch one or more desktop 3D clients
/tmp/arena3d_client --url=ws://127.0.0.1:8765/arena --name=alice --minimap=/tmp/alice_map.png
/tmp/arena3d_client --url=ws://127.0.0.1:8765/arena --name=bob
```

Controls in the desktop client:
- **WASD / Arrow keys**: Move player sphere
- **Space**: Jump
- **F / Left Shift**: Radial physics shockwave blast (knock crates/opponents off the corners for points!)
- **Q / E**: Orbit 3D camera
- **M**: Export a 128×128 top-down minimap PNG via `@ferrits/stb_image`
- **Esc**: Quit

## Headless Multiplayer Test

```bash
# Run server for 90 ticks on an ephemeral port and connect two headless clients
/tmp/arena3d_server --port=0 --max-ticks=90
# (Use the printed `READY <port>` value)
/tmp/arena3d_client --headless --url=ws://127.0.0.1:<port>/arena --ticks=40 --name=p1 --minimap=/tmp/p1_minimap.png
/tmp/arena3d_client --headless --url=ws://127.0.0.1:<port>/arena --ticks=40 --name=p2
```

Or run the full automated Rust E2E suite (native multiplayer + RC leak check + PNG verification + `wasm32-browser` build & headless Chrome execution):

```bash
cargo test --release -p ferrits --test arena3d_e2e
```

## Browser Build & Run (`wasm32-browser`)

```bash
# Run directly in headless Chrome (prints BROWSER_SIM_OK with stb_image PNG & DOM verification)
./target/release/ferrits run --release --target wasm32-browser examples/arena3d/browser_client.ts

# Or build static browser artifacts (.wasm + ferrits.js + .html)
./target/release/ferrits build --release --target wasm32-browser \
  examples/arena3d/browser_client.ts -o /tmp/arena3d_web/arena3d.wasm
```
