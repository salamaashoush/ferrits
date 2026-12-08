# Multiplayer 3D Physics Arena (`examples/arena3d/`)

End-to-end flagship demo exercising four `tsllvm` pillars together:

- **`@tsllvm/box3d`** — authoritative 60 Hz 3D rigid-body physics (`ArenaWorld`: 24×24 m arena, 4 boundary walls, 36 stacked/scattered dynamic crates, dynamic player spheres)
- **`@tsllvm/lz4`** — LZ4-framed binary snapshot compression (`compressFrame` / `decompressFrame`) over zero-alloc `Float32Array` + `DataView` snapshot packing
- **`ws` (`WebSocketServer` + `WebSocket`)** — room-based single-frame broadcast (`wss.publish("arena", packet)`) and compact 20-byte binary player input packets
- **`@tsllvm/raylib` & `wasm32-browser`** — interactive 3D desktop client with HUD, `--headless` automated E2E mode (zero RC leaks under `--release --rc-check`), and a browser WebAssembly build

## Files

| File | Purpose |
| --- | --- |
| `protocol.ts` | Binary framing (`MSG_WELCOME`, `MSG_INPUT`, `MSG_SNAPSHOT`) + `SnapshotBuffer` (`@tsllvm/lz4`) |
| `sim.ts` | Authoritative `ArenaWorld` over `@tsllvm/box3d` (`Body3D.getTransformInto` zero-alloc packing) |
| `server.ts` | 60 Hz `WebSocketServer` broadcasting LZ4-compressed snapshots via `wss.publish("arena", ...)` |
| `client.ts` | 3D `@tsllvm/raylib` client (interactive desktop + `--headless` mode for automated tests) |
| `browser_client.ts` | `wasm32-browser` build combining `@tsllvm/box3d`, `@tsllvm/lz4`, and browser `WebSocket` |

## Building & Running

```bash
# 1. Build authoritative server and desktop 3D client (release + Perceus RC check)
./target/release/tsllvm build --release --rc-check examples/arena3d/server.ts -o /tmp/arena3d_server
./target/release/tsllvm build --release --rc-check examples/arena3d/client.ts -o /tmp/arena3d_client

# 2. Start the server
/tmp/arena3d_server --port=8765

# 3. Launch one or more desktop 3D clients
/tmp/arena3d_client --url=ws://127.0.0.1:8765/arena --name=alice
/tmp/arena3d_client --url=ws://127.0.0.1:8765/arena --name=bob
```

Controls in the desktop client:
- **WASD / Arrow keys**: Move player sphere
- **Space**: Jump
- **F / Left Shift**: Radial physics shockwave blast
- **Q / E**: Orbit 3D camera
- **Esc**: Quit

## Headless Multiplayer Test

```bash
# Run server for 90 ticks on an ephemeral port and connect two headless clients
/tmp/arena3d_server --port=0 --max-ticks=90
# (Use the printed `READY <port>` value)
/tmp/arena3d_client --headless --url=ws://127.0.0.1:<port>/arena --ticks=40 --name=p1
/tmp/arena3d_client --headless --url=ws://127.0.0.1:<port>/arena --ticks=40 --name=p2
```

Or run the full automated Rust E2E suite:

```bash
cargo test --release -p tsllvm --test arena3d_e2e
```

## Browser Build (`wasm32-browser`)

```bash
./target/release/tsllvm build --release --target wasm32-browser \
  examples/arena3d/browser_client.ts -o /tmp/arena3d_web
```
