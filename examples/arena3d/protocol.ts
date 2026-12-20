// Shared binary wire protocol + LZ4-framed snapshot codec for the
// Multiplayer 3D Physics Arena (`@ferrits/lz4`).
//
// Wire framing (all little-endian):
//   MSG_WELCOME (12 bytes):
//     [magic: u32, type: u8, reserved: u8, playerId: u16, bodyId: u16, arenaHalf: u16]
//
//   MSG_INPUT (20 bytes):
//     [magic: u32, type: u8, buttons: u8, seq: u16, moveX: f32, moveZ: f32, yaw: f32]
//
//   MSG_PING / MSG_PONG (9 bytes):
//     [type: u8, clientTimeMs: f64]
//
//   MSG_SNAPSHOT (8-byte header + LZ4 frame):
//     Header: [magic: u32, type: u8, flags: u8, reserved: u16]
//     LZ4 frame payload (produced by `compressFrame` / decoded by `decompressFrame`):
//       [tick: u32, bodyCount: u16, playerCount: u16, ...scores, ...bodies]
//     Each score entry (4 bytes, 4-byte aligned):
//       [playerId: u16, score: u16]
//     Each body (32 bytes, 4-byte aligned):
//       [id: u16, kind: u8, flags: u8, px: f32, py: f32, pz: f32, qx: f32, qy: f32, qz: f32, qw: f32]

import { compressFrame, decompressFrame } from "../../packages/lz4/src/index.ts";

export const MAGIC = 0x33445241; // "ARD3"
export const MSG_INPUT = 1;
export const MSG_SNAPSHOT = 2;
export const MSG_WELCOME = 3;
export const MSG_PING = 4;
export const MSG_PONG = 5;

export const BODY_KIND_CRATE = 1;
export const BODY_KIND_PLAYER = 2;

export const BODY_FLAG_AWAKE = 1;

export const BTN_JUMP = 1;
export const BTN_IMPULSE = 2;

export const WIRE_HEADER_BYTES = 8;
export const SNAPSHOT_HEADER_BYTES = 8;
export const SCORE_STRIDE_BYTES = 4;
export const BODY_STRIDE_BYTES = 32;
export const INPUT_PACKET_BYTES = 20;
export const WELCOME_PACKET_BYTES = 12;
export const PING_PACKET_BYTES = 9;
export const MAX_PLAYERS = 64;
export const MAX_BODIES = 256;
export const MAX_SNAPSHOT_BYTES =
  SNAPSHOT_HEADER_BYTES + MAX_PLAYERS * SCORE_STRIDE_BYTES + MAX_BODIES * BODY_STRIDE_BYTES;

export interface InputState {
  seq: number;
  buttons: number;
  moveX: number;
  moveZ: number;
  yaw: number;
}

export interface WelcomeInfo {
  playerId: number;
  bodyId: number;
  arenaHalf: number;
}

/**
 * Read the 1-byte message type for any valid Arena3D packet.
 * Handles compact 9-byte `MSG_PING`/`MSG_PONG` packets as well as `MAGIC`-framed packets.
 */
export function packetType(packet: Uint8Array): number {
  if (packet.length === PING_PACKET_BYTES) {
    const first = packet[0]!;
    if (first === MSG_PING || first === MSG_PONG) return first;
  }
  if (packet.length < 5) return 0;
  const view = new DataView(packet.buffer, packet.byteOffset, packet.byteLength);
  if (view.getUint32(0, true) !== MAGIC) return 0;
  return view.getUint8(4);
}

/** Zero-alloc encode of a 9-byte `MSG_PING` packet `[type: u8, clientTimeMs: f64]`. */
export function encodePingInto(dst: Uint8Array, clientTimeMs: number): Uint8Array {
  const view = new DataView(dst.buffer, dst.byteOffset, dst.byteLength);
  view.setUint8(0, MSG_PING);
  view.setFloat64(1, clientTimeMs, true);
  return dst;
}

/** Zero-alloc encode of a 9-byte `MSG_PONG` packet `[type: u8, clientTimeMs: f64]`. */
export function encodePongInto(dst: Uint8Array, clientTimeMs: number): Uint8Array {
  const view = new DataView(dst.buffer, dst.byteOffset, dst.byteLength);
  view.setUint8(0, MSG_PONG);
  view.setFloat64(1, clientTimeMs, true);
  return dst;
}

/** Decode a 9-byte `MSG_PING` packet, returning `clientTimeMs` or `NaN` if invalid. */
export function decodePing(packet: Uint8Array): number {
  if (packet.length !== PING_PACKET_BYTES || packet[0] !== MSG_PING) return Number.NaN;
  const view = new DataView(packet.buffer, packet.byteOffset, packet.byteLength);
  return view.getFloat64(1, true);
}

/** Decode a 9-byte `MSG_PONG` packet, returning `clientTimeMs` or `NaN` if invalid. */
export function decodePong(packet: Uint8Array): number {
  if (packet.length !== PING_PACKET_BYTES || packet[0] !== MSG_PONG) return Number.NaN;
  const view = new DataView(packet.buffer, packet.byteOffset, packet.byteLength);
  return view.getFloat64(1, true);
}

/** Encode a 12-byte `MSG_WELCOME` packet into a new `Uint8Array`. */
export function encodeWelcome(playerId: number, bodyId: number, arenaHalf: number): Uint8Array {
  const out = new Uint8Array(WELCOME_PACKET_BYTES);
  const view = new DataView(out.buffer, out.byteOffset, out.byteLength);
  view.setUint32(0, MAGIC, true);
  view.setUint8(4, MSG_WELCOME);
  view.setUint8(5, 0);
  view.setUint16(6, playerId & 0xffff, true);
  view.setUint16(8, bodyId & 0xffff, true);
  view.setUint16(10, arenaHalf & 0xffff, true);
  return out;
}

/** Decode a 12-byte `MSG_WELCOME` packet, or return `null` if invalid. */
export function decodeWelcome(packet: Uint8Array): WelcomeInfo | null {
  if (packet.length < WELCOME_PACKET_BYTES) return null;
  const view = new DataView(packet.buffer, packet.byteOffset, packet.byteLength);
  if (view.getUint32(0, true) !== MAGIC || view.getUint8(4) !== MSG_WELCOME) {
    return null;
  }
  return {
    playerId: view.getUint16(6, true),
    bodyId: view.getUint16(8, true),
    arenaHalf: view.getUint16(10, true),
  };
}

/** Zero-alloc encode of a 20-byte `MSG_INPUT` packet into `dst` (length >= 20). */
export function encodeInputInto(
  dst: Uint8Array,
  seq: number,
  buttons: number,
  moveX: number,
  moveZ: number,
  yaw: number,
): Uint8Array {
  const view = new DataView(dst.buffer, dst.byteOffset, dst.byteLength);
  view.setUint32(0, MAGIC, true);
  view.setUint8(4, MSG_INPUT);
  view.setUint8(5, buttons & 0xff);
  view.setUint16(6, seq & 0xffff, true);
  view.setFloat32(8, moveX, true);
  view.setFloat32(12, moveZ, true);
  view.setFloat32(16, yaw, true);
  return dst;
}

/** Allocate and encode a 20-byte `MSG_INPUT` packet. */
export function encodeInput(
  seq: number,
  buttons: number,
  moveX: number,
  moveZ: number,
  yaw: number,
): Uint8Array {
  return encodeInputInto(new Uint8Array(INPUT_PACKET_BYTES), seq, buttons, moveX, moveZ, yaw);
}

/** Decode a 20-byte `MSG_INPUT` packet into `out`; returns `true` if valid. */
export function decodeInputInto(packet: Uint8Array, out: InputState): boolean {
  if (packet.length < INPUT_PACKET_BYTES) return false;
  const view = new DataView(packet.buffer, packet.byteOffset, packet.byteLength);
  if (view.getUint32(0, true) !== MAGIC || view.getUint8(4) !== MSG_INPUT) {
    return false;
  }
  out.buttons = view.getUint8(5);
  out.seq = view.getUint16(6, true);
  out.moveX = view.getFloat32(8, true);
  out.moveZ = view.getFloat32(12, true);
  out.yaw = view.getFloat32(16, true);
  return true;
}

/** Compress raw snapshot bytes into a framed `MSG_SNAPSHOT` wire packet using `@ferrits/lz4`. */
export function encodeSnapshot(rawSnapshot: Uint8Array): Uint8Array {
  const lz4Frame = compressFrame(rawSnapshot);
  const packet = new Uint8Array(WIRE_HEADER_BYTES + lz4Frame.length);
  const view = new DataView(packet.buffer, packet.byteOffset, packet.byteLength);
  view.setUint32(0, MAGIC, true);
  view.setUint8(4, MSG_SNAPSHOT);
  view.setUint8(5, 0);
  view.setUint16(6, 0, true);
  packet.set(lz4Frame, WIRE_HEADER_BYTES);
  return packet;
}

/** Validate and LZ4-decompress a `MSG_SNAPSHOT` wire packet back to raw snapshot bytes. */
export function decodeSnapshot(packet: Uint8Array): Uint8Array {
  if (packet.length <= WIRE_HEADER_BYTES) {
    throw new Error("Arena3D snapshot packet truncated");
  }
  const view = new DataView(packet.buffer, packet.byteOffset, packet.byteLength);
  if (view.getUint32(0, true) !== MAGIC || view.getUint8(4) !== MSG_SNAPSHOT) {
    throw new Error("Arena3D snapshot packet has invalid magic or type");
  }
  return decompressFrame(packet.subarray(WIRE_HEADER_BYTES), MAX_SNAPSHOT_BYTES);
}

/**
 * Reusable zero-allocation packing/unpacking buffer for 3D world snapshots.
 * Holds a single backing `ArrayBuffer` viewed as both `Uint8Array`, `DataView`,
 * and `Float32Array` so per-player scores and per-body transforms pack/read
 * without heap churn.
 */
export class SnapshotBuffer {
  readonly raw: Uint8Array;
  readonly view: DataView;
  readonly f32: Float32Array;
  readonly capacity: number;
  readonly maxPlayers: number;

  tick = 0;
  bodyCount = 0;
  playerCount = 0;
  rawBytes = 0;
  compressedBytes = 0;
  private bodiesByteOffset = SNAPSHOT_HEADER_BYTES;

  constructor(maxBodies = MAX_BODIES, maxPlayers = MAX_PLAYERS) {
    this.capacity = maxBodies;
    this.maxPlayers = maxPlayers;
    const totalBytes =
      SNAPSHOT_HEADER_BYTES + maxPlayers * SCORE_STRIDE_BYTES + maxBodies * BODY_STRIDE_BYTES;
    this.raw = new Uint8Array(totalBytes);
    this.view = new DataView(this.raw.buffer, this.raw.byteOffset, this.raw.byteLength);
    this.f32 = new Float32Array(this.raw.buffer, this.raw.byteOffset, totalBytes / 4);
  }

  beginWrite(tick: number, bodyCount: number, playerCount: number): void {
    const count = bodyCount < this.capacity ? bodyCount : this.capacity;
    const pCount = playerCount < this.maxPlayers ? playerCount : this.maxPlayers;
    this.tick = tick;
    this.bodyCount = count;
    this.playerCount = pCount;
    this.bodiesByteOffset = SNAPSHOT_HEADER_BYTES + pCount * SCORE_STRIDE_BYTES;
    this.rawBytes = this.bodiesByteOffset + count * BODY_STRIDE_BYTES;
    this.view.setUint32(0, tick >>> 0, true);
    this.view.setUint16(4, count & 0xffff, true);
    this.view.setUint16(6, pCount & 0xffff, true);
  }

  /** Write one `[playerId: u16, score: u16]` score entry right after the header. */
  writeScore(index: number, playerId: number, score: number): void {
    const byteOff = SNAPSHOT_HEADER_BYTES + index * SCORE_STRIDE_BYTES;
    this.view.setUint16(byteOff, playerId & 0xffff, true);
    this.view.setUint16(byteOff + 2, score & 0xffff, true);
  }

  /** Write one body record from a 7-float `[px, py, pz, qx, qy, qz, qw]` transform. */
  writeBody(index: number, id: number, kind: number, flags: number, xform7: Float32Array): void {
    const byteOff = this.bodiesByteOffset + index * BODY_STRIDE_BYTES;
    this.view.setUint16(byteOff, id & 0xffff, true);
    this.view.setUint8(byteOff + 2, kind & 0xff);
    this.view.setUint8(byteOff + 3, flags & 0xff);
    const fOff = (byteOff + 4) >> 2;
    this.f32[fOff] = xform7[0]!;
    this.f32[fOff + 1] = xform7[1]!;
    this.f32[fOff + 2] = xform7[2]!;
    this.f32[fOff + 3] = xform7[3]!;
    this.f32[fOff + 4] = xform7[4]!;
    this.f32[fOff + 5] = xform7[5]!;
    this.f32[fOff + 6] = xform7[6]!;
  }

  /** Compress the written snapshot slice with LZ4 and return the wire packet. */
  encodePacket(): Uint8Array {
    const slice = this.raw.subarray(0, this.rawBytes);
    const packet = encodeSnapshot(slice);
    this.compressedBytes = packet.length;
    return packet;
  }

  /** Decompress a `MSG_SNAPSHOT` wire packet into this reusable buffer. */
  decodePacket(packet: Uint8Array): boolean {
    const decoded = decodeSnapshot(packet);
    if (decoded.length < SNAPSHOT_HEADER_BYTES || decoded.length > this.raw.length) {
      return false;
    }
    this.raw.set(decoded, 0);
    this.rawBytes = decoded.length;
    this.compressedBytes = packet.length;
    this.tick = this.view.getUint32(0, true);
    this.bodyCount = this.view.getUint16(4, true);
    this.playerCount = this.view.getUint16(6, true);
    this.bodiesByteOffset = SNAPSHOT_HEADER_BYTES + this.playerCount * SCORE_STRIDE_BYTES;
    const expected = this.bodiesByteOffset + this.bodyCount * BODY_STRIDE_BYTES;
    return (
      decoded.length >= expected &&
      this.bodyCount <= this.capacity &&
      this.playerCount <= this.maxPlayers
    );
  }

  /** Zero-alloc copy from another decoded `SnapshotBuffer`. */
  copyFrom(other: SnapshotBuffer): void {
    const len = other.rawBytes;
    if (len > 0) {
      this.raw.set(other.raw.subarray(0, len), 0);
    }
    this.tick = other.tick;
    this.bodyCount = other.bodyCount;
    this.playerCount = other.playerCount;
    this.rawBytes = other.rawBytes;
    this.compressedBytes = other.compressedBytes;
    this.bodiesByteOffset = other.bodiesByteOffset;
  }

  scorePlayerId(index: number): number {
    return this.view.getUint16(SNAPSHOT_HEADER_BYTES + index * SCORE_STRIDE_BYTES, true);
  }

  scoreValue(index: number): number {
    return this.view.getUint16(SNAPSHOT_HEADER_BYTES + index * SCORE_STRIDE_BYTES + 2, true);
  }

  scoreForPlayer(playerId: number): number {
    for (let i = 0; i < this.playerCount; i++) {
      if (this.scorePlayerId(i) === playerId) return this.scoreValue(i);
    }
    return 0;
  }

  bodyId(index: number): number {
    return this.view.getUint16(this.bodiesByteOffset + index * BODY_STRIDE_BYTES, true);
  }

  bodyKind(index: number): number {
    return this.view.getUint8(this.bodiesByteOffset + index * BODY_STRIDE_BYTES + 2);
  }

  bodyFlags(index: number): number {
    return this.view.getUint8(this.bodiesByteOffset + index * BODY_STRIDE_BYTES + 3);
  }

  bodyPx(index: number): number {
    return this.f32[(this.bodiesByteOffset + index * BODY_STRIDE_BYTES + 4) >> 2]!;
  }

  bodyPy(index: number): number {
    return this.f32[(this.bodiesByteOffset + index * BODY_STRIDE_BYTES + 8) >> 2]!;
  }

  bodyPz(index: number): number {
    return this.f32[(this.bodiesByteOffset + index * BODY_STRIDE_BYTES + 12) >> 2]!;
  }

  bodyQx(index: number): number {
    return this.f32[(this.bodiesByteOffset + index * BODY_STRIDE_BYTES + 16) >> 2]!;
  }

  bodyQy(index: number): number {
    return this.f32[(this.bodiesByteOffset + index * BODY_STRIDE_BYTES + 20) >> 2]!;
  }

  bodyQz(index: number): number {
    return this.f32[(this.bodiesByteOffset + index * BODY_STRIDE_BYTES + 24) >> 2]!;
  }

  bodyQw(index: number): number {
    return this.f32[(this.bodiesByteOffset + index * BODY_STRIDE_BYTES + 28) >> 2]!;
  }
}
