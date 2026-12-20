// Pure-TypeScript top-down minimap + isometric 3D software RGBA renderer
// with `@ferrits/stb_image` PNG encoding and Lanczos/Mitchell RGBA resizing.
//
// Zero OS dependencies: compiles and runs identically on native targets
// (`server.ts`, `client.ts`) AND `--target wasm32-browser` (`browser_client.ts`).

import { encodePNG, resizeRGBA } from "../../packages/stb_image/src/index.ts";
import { BODY_KIND_CRATE, BODY_KIND_PLAYER, SnapshotBuffer } from "./protocol.ts";

export const MINIMAP_SIZE = 128;
export const MINIMAP_THUMB_SIZE = 64;
export const ISO_WIDTH = 256;
export const ISO_HEIGHT = 192;

const DEFAULT_WALL_HALF_SPAN = 7.5;

// Matches `CRATE_PALETTE` in `client.ts`: orange, gold, lime, skyblue, purple, red, green, blue.
const CRATE_RGB: number[][] = [
  [255, 161, 0],
  [255, 203, 0],
  [0, 190, 62],
  [102, 191, 255],
  [185, 110, 245],
  [235, 64, 72],
  [48, 210, 120],
  [54, 138, 245],
];

const minimapScratch = new Uint8Array(MINIMAP_SIZE * MINIMAP_SIZE * 4);
const isoScratch = new Uint8Array(ISO_WIDTH * ISO_HEIGHT * 4);

function clampByte(v: number): number {
  if (v <= 0) return 0;
  if (v >= 255) return 255;
  return v | 0;
}

function setPixel(
  rgba: Uint8Array,
  w: number,
  h: number,
  x: number,
  y: number,
  r: number,
  g: number,
  b: number,
  a = 255,
): void {
  if (x < 0 || y < 0 || x >= w || y >= h) return;
  const off = (y * w + x) * 4;
  rgba[off] = r;
  rgba[off + 1] = g;
  rgba[off + 2] = b;
  rgba[off + 3] = a;
}

function blendPixel(
  rgba: Uint8Array,
  w: number,
  h: number,
  x: number,
  y: number,
  r: number,
  g: number,
  b: number,
  alpha: number,
): void {
  if (x < 0 || y < 0 || x >= w || y >= h || alpha <= 0) return;
  const off = (y * w + x) * 4;
  const inv = 1 - alpha;
  rgba[off] = clampByte(rgba[off]! * inv + r * alpha);
  rgba[off + 1] = clampByte(rgba[off + 1]! * inv + g * alpha);
  rgba[off + 2] = clampByte(rgba[off + 2]! * inv + b * alpha);
  rgba[off + 3] = 255;
}

function fillRect(
  rgba: Uint8Array,
  w: number,
  h: number,
  x0: number,
  y0: number,
  rw: number,
  rh: number,
  r: number,
  g: number,
  b: number,
): void {
  const sx = x0 < 0 ? 0 : x0;
  const sy = y0 < 0 ? 0 : y0;
  const ex = x0 + rw > w ? w : x0 + rw;
  const ey = y0 + rh > h ? h : y0 + rh;
  for (let y = sy; y < ey; y++) {
    for (let x = sx; x < ex; x++) {
      const off = (y * w + x) * 4;
      rgba[off] = r;
      rgba[off + 1] = g;
      rgba[off + 2] = b;
      rgba[off + 3] = 255;
    }
  }
}

function drawGlowDisc(
  rgba: Uint8Array,
  w: number,
  h: number,
  cx: number,
  cy: number,
  coreR: number,
  haloR: number,
  r: number,
  g: number,
  b: number,
  centerWhite: boolean,
): void {
  const minX = Math.floor(cx - haloR);
  const maxX = Math.ceil(cx + haloR);
  const minY = Math.floor(cy - haloR);
  const maxY = Math.ceil(cy + haloR);
  const haloSq = haloR * haloR;
  const coreSq = coreR * coreR;

  for (let py = minY; py <= maxY; py++) {
    for (let px = minX; px <= maxX; px++) {
      const dx = px + 0.5 - cx;
      const dy = py + 0.5 - cy;
      const dSq = dx * dx + dy * dy;
      if (dSq > haloSq) continue;
      if (dSq <= coreSq) {
        if (centerWhite && dSq <= coreSq * 0.25) {
          setPixel(rgba, w, h, px, py, 255, 255, 255, 255);
        } else {
          setPixel(rgba, w, h, px, py, r, g, b, 255);
        }
      } else {
        const dist = Math.sqrt(dSq);
        const t = 1.0 - (dist - coreR) / Math.max(0.001, haloR - coreR);
        blendPixel(rgba, w, h, px, py, r, g, b, t * t * 0.65);
      }
    }
  }
}

/**
 * Render a top-down `size x size` RGBA8888 minimap directly from a decoded `SnapshotBuffer`.
 * Draws the arena floor grid, corner knock-off drop zones, perimeter guard walls,
 * height-shaded color-coded crates, and glowing player markers.
 */
export function renderMinimapRGBA(
  snap: SnapshotBuffer,
  outRgba: Uint8Array,
  size = MINIMAP_SIZE,
  myBodyId = 0,
  arenaHalf = 12,
  wallHalfSpan = DEFAULT_WALL_HALF_SPAN,
): void {
  const worldMargin = arenaHalf + 2.5;
  const worldSpan = worldMargin * 2;
  const pxPerMeter = size / worldSpan;

  // 1. Background, corner hazard drop zones, arena floor & 2m grid lines.
  for (let py = 0; py < size; py++) {
    const wz = ((py + 0.5) / size - 0.5) * worldSpan;
    const absZ = Math.abs(wz);
    for (let px = 0; px < size; px++) {
      const wx = ((px + 0.5) / size - 0.5) * worldSpan;
      const absX = Math.abs(wx);
      const off = (py * size + px) * 4;

      if (absX <= arenaHalf && absZ <= arenaHalf) {
        // Inside arena floor
        const gx = Math.abs(wx - Math.round(wx * 0.5) * 2.0);
        const gz = Math.abs(wz - Math.round(wz * 0.5) * 2.0);
        const gridTol = 0.6 / pxPerMeter;
        const isOrigin = absX < gridTol * 1.2 || absZ < gridTol * 1.2;
        const isGrid = gx < gridTol || gz < gridTol;
        if (isOrigin) {
          outRgba[off] = 66;
          outRgba[off + 1] = 80;
          outRgba[off + 2] = 108;
        } else if (isGrid) {
          outRgba[off] = 46;
          outRgba[off + 1] = 56;
          outRgba[off + 2] = 76;
        } else {
          outRgba[off] = 32;
          outRgba[off + 1] = 40;
          outRgba[off + 2] = 56;
        }
        outRgba[off + 3] = 255;
      } else {
        // Outside floor: highlight corner knock-off void subtly.
        const inCornerVoid = absX > wallHalfSpan && absZ > wallHalfSpan;
        outRgba[off] = inCornerVoid ? 36 : 16;
        outRgba[off + 1] = inCornerVoid ? 20 : 20;
        outRgba[off + 2] = inCornerVoid ? 30 : 32;
        outRgba[off + 3] = 255;
      }
    }
  }

  // 2. Perimeter guard walls (N, S, W, E centered strips spanning [-wallHalfSpan, +wallHalfSpan]).
  const toPx = (w: number): number => Math.round((w / worldSpan + 0.5) * size);
  const wallThickPx = Math.max(2, Math.round(1.0 * pxPerMeter));
  const spanMin = toPx(-wallHalfSpan);
  const spanMax = toPx(wallHalfSpan);
  const spanPx = Math.max(2, spanMax - spanMin);
  const northY = toPx(-(arenaHalf + 1.0));
  const southY = toPx(arenaHalf);
  const westX = toPx(-(arenaHalf + 1.0));
  const eastX = toPx(arenaHalf);

  fillRect(outRgba, size, size, spanMin, northY, spanPx, wallThickPx, 134, 152, 184);
  fillRect(outRgba, size, size, spanMin, southY, spanPx, wallThickPx, 134, 152, 184);
  fillRect(outRgba, size, size, westX, spanMin, wallThickPx, spanPx, 134, 152, 184);
  fillRect(outRgba, size, size, eastX, spanMin, wallThickPx, spanPx, 134, 152, 184);

  // 3. Dynamic crates (sorted roughly low-to-high by height `py` via two passes: low then stacked).
  const crateHalfPx = Math.max(2, Math.round(0.55 * pxPerMeter));
  for (let pass = 0; pass < 2; pass++) {
    for (let i = 0; i < snap.bodyCount; i++) {
      if (snap.bodyKind(i) !== BODY_KIND_CRATE) continue;
      const py = snap.bodyPy(i);
      if (pass === 0 && py > 1.2) continue;
      if (pass === 1 && py <= 1.2) continue;

      const id = snap.bodyId(i);
      const px = snap.bodyPx(i);
      const pz = snap.bodyPz(i);
      const sx = toPx(px);
      const sy = toPx(pz);

      const base = CRATE_RGB[id % CRATE_RGB.length]!;
      const shade = Math.max(0.55, Math.min(1.35, 0.78 + py * 0.14));
      const r = clampByte(base[0]! * shade);
      const g = clampByte(base[1]! * shade);
      const b = clampByte(base[2]! * shade);

      const x0 = sx - crateHalfPx;
      const y0 = sy - crateHalfPx;
      const side = crateHalfPx * 2 + 1;
      // 1px dark outline + shaded crate interior
      fillRect(outRgba, size, size, x0, y0, side, side, 16, 20, 28);
      if (side > 2) {
        fillRect(outRgba, size, size, x0 + 1, y0 + 1, side - 2, side - 2, r, g, b);
      }
    }
  }

  // 4. Glowing player markers drawn on top of crates.
  const coreR = Math.max(2.6, 0.65 * pxPerMeter);
  const haloR = coreR * 2.1;
  for (let i = 0; i < snap.bodyCount; i++) {
    if (snap.bodyKind(i) !== BODY_KIND_PLAYER) continue;
    const id = snap.bodyId(i);
    const cx = (snap.bodyPx(i) / worldSpan + 0.5) * size;
    const cy = (snap.bodyPz(i) / worldSpan + 0.5) * size;
    const isMe = myBodyId > 0 && id === myBodyId;
    if (isMe) {
      drawGlowDisc(outRgba, size, size, cx, cy, coreR, haloR, 88, 224, 255, true);
    } else {
      drawGlowDisc(outRgba, size, size, cx, cy, coreR, haloR, 250, 74, 214, true);
    }
  }
}

/**
 * Render an isometric 3D software view (`width x height` RGBA8888) of the arena
 * directly from a decoded `SnapshotBuffer` (ideal for browser DOM display).
 */
export function renderIsometricRGBA(
  snap: SnapshotBuffer,
  outRgba: Uint8Array,
  width = ISO_WIDTH,
  height = ISO_HEIGHT,
  myBodyId = 0,
  arenaHalf = 12,
): void {
  // 1. Vertical twilight sky gradient
  for (let y = 0; y < height; y++) {
    const t = y / Math.max(1, height - 1);
    const r = clampByte(16 + t * 14);
    const g = clampByte(22 + t * 18);
    const b = clampByte(38 + t * 24);
    for (let x = 0; x < width; x++) {
      const off = (y * width + x) * 4;
      outRgba[off] = r;
      outRgba[off + 1] = g;
      outRgba[off + 2] = b;
      outRgba[off + 3] = 255;
    }
  }

  const originX = width * 0.5;
  const originY = height * 0.54;
  const scaleX = width / (arenaHalf * 4.7);
  const scaleZ = scaleX * 0.52;
  const scaleY = scaleX * 1.15;

  const projectX = (wx: number, wz: number): number => originX + (wx - wz) * scaleX;
  const projectY = (wx: number, wy: number, wz: number): number =>
    originY + (wx + wz) * scaleZ - wy * scaleY;

  // 2. Rasterize isometric arena floor diamond with 2m checkerboard & grid.
  for (let py = 0; py < height; py++) {
    for (let px = 0; px < width; px++) {
      const u = (px - originX) / scaleX;
      const v = (py - originY) / scaleZ;
      const wx = 0.5 * (u + v);
      const wz = 0.5 * (v - u);
      if (Math.abs(wx) <= arenaHalf && Math.abs(wz) <= arenaHalf) {
        const checker = ((Math.floor(wx * 0.5) + Math.floor(wz * 0.5)) & 1) === 0;
        const border = Math.abs(wx) > arenaHalf - 0.35 || Math.abs(wz) > arenaHalf - 0.35;
        const off = (py * width + px) * 4;
        if (border) {
          outRgba[off] = 94;
          outRgba[off + 1] = 112;
          outRgba[off + 2] = 142;
        } else if (checker) {
          outRgba[off] = 44;
          outRgba[off + 1] = 54;
          outRgba[off + 2] = 74;
        } else {
          outRgba[off] = 36;
          outRgba[off + 1] = 44;
          outRgba[off + 2] = 62;
        }
        outRgba[off + 3] = 255;
      }
    }
  }

  // 3. Depth-sort bodies back-to-front by `(px + pz) + py * 0.15` (simple insertion sort).
  const count = snap.bodyCount;
  const order = new Int32Array(count);
  const keys = new Float32Array(count);
  for (let i = 0; i < count; i++) {
    order[i] = i;
    keys[i] = snap.bodyPx(i) + snap.bodyPz(i) + snap.bodyPy(i) * 0.15;
  }
  for (let i = 1; i < count; i++) {
    const idx = order[i]!;
    const k = keys[i]!;
    let j = i - 1;
    while (j >= 0 && keys[j]! > k) {
      order[j + 1] = order[j]!;
      keys[j + 1] = keys[j]!;
      j--;
    }
    order[j + 1] = idx;
    keys[j + 1] = k;
  }

  // 4. Draw shaded isometric crates and glowing player spheres back-to-front.
  const boxHalfW = Math.max(3, Math.round(scaleX * 0.92));
  const boxH = Math.max(4, Math.round(scaleY * 0.95));
  const topHalfH = Math.max(2, Math.round(scaleZ * 0.92));

  for (let k = 0; k < count; k++) {
    const i = order[k]!;
    const id = snap.bodyId(i);
    const kind = snap.bodyKind(i);
    const wx = snap.bodyPx(i);
    const wy = snap.bodyPy(i);
    const wz = snap.bodyPz(i);

    const sx = Math.round(projectX(wx, wz));
    const sy = Math.round(projectY(wx, wy, wz));
    const groundY = Math.round(projectY(wx, 0, wz));

    // Soft contact shadow on the arena floor
    if (wy >= 0 && Math.abs(wx) <= arenaHalf && Math.abs(wz) <= arenaHalf) {
      drawGlowDisc(outRgba, width, height, sx, groundY, boxHalfW * 0.55, boxHalfW * 0.95, 10, 14, 22, false);
    }

    if (kind === BODY_KIND_CRATE) {
      const base = CRATE_RGB[id % CRATE_RGB.length]!;
      const topR = clampByte(base[0]! * 1.12);
      const topG = clampByte(base[1]! * 1.12);
      const topB = clampByte(base[2]! * 1.12);
      const leftR = clampByte(base[0]! * 0.82);
      const leftG = clampByte(base[1]! * 0.82);
      const leftB = clampByte(base[2]! * 0.82);
      const rightR = clampByte(base[0]! * 0.62);
      const rightG = clampByte(base[1]! * 0.62);
      const rightB = clampByte(base[2]! * 0.62);

      // Left & right vertical faces
      fillRect(outRgba, width, height, sx - boxHalfW, sy - boxH, boxHalfW, boxH, leftR, leftG, leftB);
      fillRect(outRgba, width, height, sx, sy - boxH, boxHalfW, boxH, rightR, rightG, rightB);
      // Diamond top face
      const topCy = sy - boxH;
      for (let dy = -topHalfH; dy <= topHalfH; dy++) {
        const frac = 1.0 - Math.abs(dy) / Math.max(1, topHalfH + 0.5);
        const span = Math.round(boxHalfW * frac);
        for (let dx = -span; dx <= span; dx++) {
          setPixel(outRgba, width, height, sx + dx, topCy + dy, topR, topG, topB, 255);
        }
      }
    } else if (kind === BODY_KIND_PLAYER) {
      const isMe = myBodyId > 0 && id === myBodyId;
      const rad = Math.max(4, scaleX * 0.72);
      if (isMe) {
        drawGlowDisc(outRgba, width, height, sx, sy - rad * 0.6, rad, rad * 1.85, 88, 224, 255, true);
      } else {
        drawGlowDisc(outRgba, width, height, sx, sy - rad * 0.6, rad, rad * 1.85, 250, 74, 214, true);
      }
    }
  }
}

/** Render a `size x size` top-down minimap PNG via `@ferrits/stb_image`. */
export function renderMinimapPNG(
  snap: SnapshotBuffer,
  myBodyId = 0,
  arenaHalf = 12,
  size = MINIMAP_SIZE,
): Uint8Array {
  const rgba = size === MINIMAP_SIZE ? minimapScratch : new Uint8Array(size * size * 4);
  renderMinimapRGBA(snap, rgba, size, myBodyId, arenaHalf);
  return encodePNG(rgba, size, size, 4);
}

/** Render a 256x192 isometric 3D PNG via `@ferrits/stb_image`. */
export function renderIsometricPNG(
  snap: SnapshotBuffer,
  myBodyId = 0,
  arenaHalf = 12,
  width = ISO_WIDTH,
  height = ISO_HEIGHT,
): Uint8Array {
  const rgba =
    width === ISO_WIDTH && height === ISO_HEIGHT
      ? isoScratch
      : new Uint8Array(width * height * 4);
  renderIsometricRGBA(snap, rgba, width, height, myBodyId, arenaHalf);
  return encodePNG(rgba, width, height, 4);
}

export interface MinimapExportResult {
  png: Uint8Array;
  thumbRgba: Uint8Array;
  thumbPng: Uint8Array;
}

/**
 * Render the 128x128 minimap PNG AND downscale it to a 64x64 thumbnail using
 * `@ferrits/stb_image` (`encodePNG` + `resizeRGBA`).
 */
export function renderMinimapWithThumbnail(
  snap: SnapshotBuffer,
  myBodyId = 0,
  arenaHalf = 12,
): MinimapExportResult {
  renderMinimapRGBA(snap, minimapScratch, MINIMAP_SIZE, myBodyId, arenaHalf);
  const png = encodePNG(minimapScratch, MINIMAP_SIZE, MINIMAP_SIZE, 4);
  const thumbRgba = resizeRGBA(
    minimapScratch,
    MINIMAP_SIZE,
    MINIMAP_SIZE,
    MINIMAP_THUMB_SIZE,
    MINIMAP_THUMB_SIZE,
  );
  const thumbPng = encodePNG(thumbRgba, MINIMAP_THUMB_SIZE, MINIMAP_THUMB_SIZE, 4);
  return { png, thumbRgba, thumbPng };
}

const B64_CHARS = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/** Pure-TS Base64 encoder for embedding PNGs in browser `data:image/png;base64,...` URLs. */
export function encodeBase64(bytes: Uint8Array): string {
  const parts: string[] = [];
  const len = bytes.length;
  let i = 0;
  while (i + 2 < len) {
    const n = (bytes[i]! << 16) | (bytes[i + 1]! << 8) | bytes[i + 2]!;
    parts.push(
      B64_CHARS[(n >> 18) & 63]! +
        B64_CHARS[(n >> 12) & 63]! +
        B64_CHARS[(n >> 6) & 63]! +
        B64_CHARS[n & 63]!,
    );
    i += 3;
  }
  const rem = len - i;
  if (rem === 1) {
    const n = bytes[i]! << 16;
    parts.push(B64_CHARS[(n >> 18) & 63]! + B64_CHARS[(n >> 12) & 63]! + "==");
  } else if (rem === 2) {
    const n = (bytes[i]! << 16) | (bytes[i + 1]! << 8);
    parts.push(
      B64_CHARS[(n >> 18) & 63]! +
        B64_CHARS[(n >> 12) & 63]! +
        B64_CHARS[(n >> 6) & 63]! +
        "=",
    );
  }
  return parts.join("");
}
