// Authoritative 3D physics world built over `@ferrits/box3d`.
//
// Contains a 24x24m arena floor, 4 guard walls with corner knock-off drop zones,
// 36 stacked/scattered dynamic physics crates, and dynamic player spheres.
// Tracks radial shockwave knock-offs, per-player scores, and zero-leak body
// respawns when any dynamic crate or player falls below `FALL_RESPAWN_Y`.
// Snapshot packing reads transforms via `Body3D.getTransformInto` into a
// reusable `Float32Array(7)` with zero per-body heap allocations.

import { Body3D, BodyType, World3D } from "../../packages/box3d/src/index.ts";
import {
  BODY_FLAG_AWAKE,
  BODY_KIND_CRATE,
  BODY_KIND_PLAYER,
  SnapshotBuffer,
} from "./protocol.ts";

export const ARENA_HALF = 12;
export const WALL_HALF_SPAN = 7.5;
export const WALL_HEIGHT = 2.0;
export const WALL_THICKNESS = 1.0;
export const CRATE_HALF = 0.5;
export const PLAYER_RADIUS = 0.6;
export const FALL_RESPAWN_Y = -4.0;
export const KNOCKOFF_CREDIT_TICKS = 300; // 5 seconds at 60 Hz

export interface ArenaEntity {
  netId: number;
  kind: number;
  ownerId: number;
  body: Body3D;
  spawnX: number;
  spawnY: number;
  spawnZ: number;
  lastShockwaveBy: number;
  lastShockwaveTick: number;
}

export interface PlayerStats {
  playerId: number;
  score: number;
  respawns: number;
}

const xformScratch = new Float32Array(7);
const targetScratch = new Float32Array(3);
const identityQuat = { x: 0, y: 0, z: 0, w: 1 };

export class ArenaWorld {
  readonly world: World3D;
  readonly entities: ArenaEntity[] = [];
  readonly players: PlayerStats[] = [];
  tick = 0;
  totalRespawns = 0;
  totalPoints = 0;

  private nextNetId = 1;
  private destroyed = false;

  constructor() {
    this.world = new World3D({ gravity: { x: 0, y: -9.81, z: 0 }, workerCount: 1 });
    this.buildArenaBounds();
    this.spawnInitialCrates();
  }

  get playerCount(): number {
    return this.players.length;
  }

  get bodyCount(): number {
    return this.entities.length;
  }

  private buildArenaBounds(): void {
    // Ground slab: top surface at y = 0.
    const floor = this.world.createBody({
      type: BodyType.Static,
      position: { x: 0, y: -0.5, z: 0 },
    });
    floor.addBox(ARENA_HALF, 0.5, ARENA_HALF, { friction: 0.7, restitution: 0.05 });

    const wallY = WALL_HEIGHT * 0.5;
    const wallHalfH = WALL_HEIGHT * 0.5;
    const wallHalfT = WALL_THICKNESS * 0.5;
    const edge = ARENA_HALF + wallHalfT;

    // Centered N/S/E/W perimeter walls leaving open corner knock-off drop zones.
    const north = this.world.createBody({
      type: BodyType.Static,
      position: { x: 0, y: wallY, z: -edge },
    });
    north.addBox(WALL_HALF_SPAN, wallHalfH, wallHalfT, {
      friction: 0.4,
      restitution: 0.3,
    });

    const south = this.world.createBody({
      type: BodyType.Static,
      position: { x: 0, y: wallY, z: edge },
    });
    south.addBox(WALL_HALF_SPAN, wallHalfH, wallHalfT, {
      friction: 0.4,
      restitution: 0.3,
    });

    const west = this.world.createBody({
      type: BodyType.Static,
      position: { x: -edge, y: wallY, z: 0 },
    });
    west.addBox(wallHalfT, wallHalfH, WALL_HALF_SPAN, { friction: 0.4, restitution: 0.3 });

    const east = this.world.createBody({
      type: BodyType.Static,
      position: { x: edge, y: wallY, z: 0 },
    });
    east.addBox(wallHalfT, wallHalfH, WALL_HALF_SPAN, { friction: 0.4, restitution: 0.3 });
  }

  private spawnCrate(x: number, y: number, z: number): void {
    const body = this.world.createBody({
      type: BodyType.Dynamic,
      position: { x, y, z },
      linearDamping: 0.15,
      angularDamping: 0.2,
    });
    body.addBox(CRATE_HALF, CRATE_HALF, CRATE_HALF, {
      density: 1.0,
      friction: 0.55,
      restitution: 0.12,
    });
    const netId = this.nextNetId++;
    this.entities.push({
      netId,
      kind: BODY_KIND_CRATE,
      ownerId: 0,
      body,
      spawnX: x,
      spawnY: y,
      spawnZ: z,
      lastShockwaveBy: 0,
      lastShockwaveTick: 0,
    });
  }

  private spawnInitialCrates(): void {
    // 1. Central 2x2x3 crate tower (12 crates), spawned slightly elevated so
    //    gravity settles the stack immediately on tick 1.
    for (let layer = 0; layer < 3; layer++) {
      const y = 0.75 + layer * 1.15;
      for (let gx = 0; gx < 2; gx++) {
        for (let gz = 0; gz < 2; gz++) {
          const x = (gx - 0.5) * 1.12;
          const z = (gz - 0.5) * 1.12;
          this.spawnCrate(x, y, z);
        }
      }
    }

    // 2. Four corner pillars of 3 crates each (12 crates).
    const corners = [
      [-5.5, -5.5],
      [5.5, -5.5],
      [-5.5, 5.5],
      [5.5, 5.5],
    ];
    for (let c = 0; c < corners.length; c++) {
      const cx = corners[c]![0]!;
      const cz = corners[c]![1]!;
      for (let layer = 0; layer < 3; layer++) {
        this.spawnCrate(cx, 0.5 + layer * 1.0, cz);
      }
    }

    // 3. Twelve perimeter cover crates along the arena edges (36 crates total).
    const edges = [-9.5, -3.5, 3.5, 9.5];
    for (let i = 0; i < edges.length; i++) {
      const v = edges[i]!;
      this.spawnCrate(v, 0.5, -9.5);
      this.spawnCrate(v, 0.5, 9.5);
    }
    this.spawnCrate(-9.5, 0.5, -3.5);
    this.spawnCrate(-9.5, 0.5, 3.5);
    this.spawnCrate(9.5, 0.5, -3.5);
    this.spawnCrate(9.5, 0.5, 3.5);
  }

  private findPlayerStats(playerId: number): PlayerStats | null {
    for (let i = 0; i < this.players.length; i++) {
      const ps = this.players[i]!;
      if (ps.playerId === playerId) return ps;
    }
    return null;
  }

  getPlayerScore(playerId: number): number {
    const ps = this.findPlayerStats(playerId);
    return ps !== null ? ps.score : 0;
  }

  getPlayerRespawns(playerId: number): number {
    const ps = this.findPlayerStats(playerId);
    return ps !== null ? ps.respawns : 0;
  }

  /** Spawn a dynamic player sphere and return its network entity ID. */
  addPlayer(playerId: number): number {
    const angle = (playerId - 1) * 1.5707963 + 0.4;
    const radius = 3.4;
    const px = Math.cos(angle) * radius;
    const pz = Math.sin(angle) * radius;
    const py = 1.25;

    const body = this.world.createBody({
      type: BodyType.Dynamic,
      position: { x: px, y: py, z: pz },
      linearDamping: 0.7,
      angularDamping: 0.8,
    });
    body.addSphere(PLAYER_RADIUS, 0, 0, 0, {
      density: 1.8,
      friction: 0.5,
      restitution: 0.25,
    });

    const netId = this.nextNetId++;
    this.entities.push({
      netId,
      kind: BODY_KIND_PLAYER,
      ownerId: playerId,
      body,
      spawnX: px,
      spawnY: py,
      spawnZ: pz,
      lastShockwaveBy: 0,
      lastShockwaveTick: 0,
    });
    this.players.push({ playerId, score: 0, respawns: 0 });
    return netId;
  }

  /** Remove a disconnected player's body and stats from the physics world. */
  removePlayer(playerId: number): void {
    for (let i = 0; i < this.entities.length; i++) {
      const e = this.entities[i]!;
      if (e.kind === BODY_KIND_PLAYER && e.ownerId === playerId) {
        if (!this.destroyed && e.body.isValid) {
          e.body.destroy();
        }
        this.entities.splice(i, 1);
        break;
      }
    }
    for (let i = 0; i < this.players.length; i++) {
      if (this.players[i]!.playerId === playerId) {
        this.players.splice(i, 1);
        break;
      }
    }
  }

  private findPlayer(playerId: number): ArenaEntity | null {
    for (let i = 0; i < this.entities.length; i++) {
      const e = this.entities[i]!;
      if (e.kind === BODY_KIND_PLAYER && e.ownerId === playerId) {
        return e;
      }
    }
    return null;
  }

  /** Apply movement, jump, and radial shockwave impulse for a player. */
  applyInput(
    playerId: number,
    moveX: number,
    moveZ: number,
    jump: boolean,
    impulse: boolean,
  ): void {
    if (this.destroyed) return;
    const player = this.findPlayer(playerId);
    if (player === null) return;

    const body = player.body;
    let mx = Number.isFinite(moveX) ? moveX : 0;
    let mz = Number.isFinite(moveZ) ? moveZ : 0;
    const lenSq = mx * mx + mz * mz;
    if (lenSq > 1.0) {
      const inv = 1.0 / Math.sqrt(lenSq);
      mx *= inv;
      mz *= inv;
    }

    if (lenSq > 1e-4) {
      body.applyLinearImpulseToCenter(mx * 1.45, 0, mz * 1.45, true);
    }

    body.getPositionInto(targetScratch);
    const px = targetScratch[0]!;
    const py = targetScratch[1]!;
    const pz = targetScratch[2]!;

    if (jump && py <= PLAYER_RADIUS + 0.45) {
      body.applyLinearImpulseToCenter(0, 9.0, 0, true);
    }

    if (impulse) {
      // Radial shockwave pushing nearby crates and players outward + upward.
      for (let i = 0; i < this.entities.length; i++) {
        const other = this.entities[i]!;
        if (other.netId === player.netId) continue;
        other.body.getPositionInto(targetScratch);
        const dx = targetScratch[0]! - px;
        const dy = targetScratch[1]! - py;
        const dz = targetScratch[2]! - pz;
        const distSq = dx * dx + dy * dy + dz * dz;
        if (distSq > 0.01 && distSq < 42.25) {
          const dist = Math.sqrt(distSq);
          const norm = 1.0 - dist / 6.5;
          const falloff = norm * 6.5;
          other.body.applyLinearImpulseToCenter(
            (dx / dist) * falloff,
            3.0 * norm,
            (dz / dist) * falloff,
            true,
          );
          other.lastShockwaveBy = playerId;
          other.lastShockwaveTick = this.tick;
        }
      }
    }
  }

  /** Reposition any fallen dynamic body cleanly above the arena and award knock-off points. */
  private checkKnockoffsAndRespawn(): void {
    const count = this.entities.length;
    for (let i = 0; i < count; i++) {
      const e = this.entities[i]!;
      e.body.getPositionInto(targetScratch);
      if (targetScratch[1]! < FALL_RESPAWN_Y) {
        if (
          e.lastShockwaveBy !== 0 &&
          e.lastShockwaveBy !== e.ownerId &&
          this.tick - e.lastShockwaveTick <= KNOCKOFF_CREDIT_TICKS
        ) {
          const attacker = this.findPlayerStats(e.lastShockwaveBy);
          if (attacker !== null) {
            attacker.score++;
            this.totalPoints++;
          }
        }
        if (e.kind === BODY_KIND_PLAYER) {
          const victim = this.findPlayerStats(e.ownerId);
          if (victim !== null) {
            victim.respawns++;
          }
        }
        this.totalRespawns++;
        e.lastShockwaveBy = 0;
        e.lastShockwaveTick = 0;

        // Reuse the existing Box3D body in place (zero body leaks).
        const respawnY = e.spawnY > 2.5 ? e.spawnY : 2.5;
        e.body.setTransform({ x: e.spawnX, y: respawnY, z: e.spawnZ }, identityQuat);
        e.body.setLinearVelocity(0, 0, 0);
        e.body.setAngularVelocity(0, 0, 0);
        e.body.setAwake(true);
      }
    }
  }

  /** Advance the authoritative 3D simulation by one fixed step. */
  step(dt = 1 / 60): void {
    if (this.destroyed) return;
    this.world.step(dt, 4);
    this.tick++;
    this.checkKnockoffsAndRespawn();
  }

  /** Pack player scores + every dynamic entity transform into `buf` (zero-alloc) and LZ4-compress. */
  packSnapshot(buf: SnapshotBuffer): Uint8Array {
    const count = this.entities.length;
    const pCount = this.players.length;
    buf.beginWrite(this.tick, count, pCount);
    for (let i = 0; i < pCount; i++) {
      const ps = this.players[i]!;
      buf.writeScore(i, ps.playerId, ps.score);
    }
    for (let i = 0; i < count; i++) {
      const e = this.entities[i]!;
      e.body.getTransformInto(xformScratch);
      const flags = e.body.isAwake ? BODY_FLAG_AWAKE : 0;
      buf.writeBody(i, e.netId, e.kind, flags, xformScratch);
    }
    return buf.encodePacket();
  }

  destroy(): void {
    if (this.destroyed) return;
    this.destroyed = true;
    this.entities.length = 0;
    this.players.length = 0;
    this.world.destroy();
  }
}
