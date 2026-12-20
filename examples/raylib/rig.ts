// A rigged, animated model, written out as an IQM file.
//
// raylib reads five model formats and none of them is text, so the assets in
// this directory are the awkward case: `tetris.ts` writes its own WAVs because
// a sound is 44 bytes of header and some samples, and a *skinned* model is a
// skeleton, per-vertex bone weights and a table of keyframe poses. This is
// that, in the simplest of the five formats.
//
// It is here so `bestiary.ts` and `benchmarks/raylib/golden.ts` both have a model
// with an animation in it without a binary in the repository. Nothing in
// `ferrits:raylib` writes model files and nothing should: reading them is raylib's
// and writing them is a program's.
//
// ## IQM, in one paragraph
//
// A 124-byte header of counts and offsets, then the sections it points at. The
// vertex attributes are separate arrays -- positions here, normals there --
// each described by a `{type, format, size, offset}` row, which is why adding
// bone weights is another row rather than a different vertex layout. The
// animation is a table of poses quantised to 16 bits: each channel of each
// bone carries an offset and a scale, and every frame is one `unsigned short`
// per channel that is not constant.
//
// ## Two things raylib decides for you
//
// **The winding is reversed on the way in.** `LoadIQM` reads a triangle's
// three indices back to front, because IQM stores them counter-clockwise and
// raylib wants them counter-clockwise *after* its own reversal. So a triangle
// written here as `(a, b, c)` reaches the GPU as `(c, b, a)`, and `triangles`
// below is in raylib's order with the reversal done at the end. Getting it
// backwards is a model that is invisible from the outside and solid from
// within, which is backface culling doing exactly its job.
//
// **Every bone is a root.** raylib composes the bind pose from parents and
// reads an animation's keyframe poses as they come, without composing. A rig
// with a parent chain would therefore have its bind pose written in one space
// and its animation in another. A flat skeleton is the shape both halves agree
// about, and for a creature made of segments it is also the natural one.

import { Vector3, Vector4 } from "@ferrits/math/linear";

/// One bone of the skeleton, in the model's own space.
export interface RigBone {
  /// Up to 31 characters. raylib copies 32 bytes out of the name table.
  name: string;
  /// Where it sits at rest. A vertex weighted to it turns about this point.
  rest: Vector3;
}

/// Where one bone is in one frame, in the model's own space rather than its
/// parent's.
export interface BonePose {
  translation: Vector3;
  /// A quaternion, `x, y, z, w`.
  rotation: Vector4;
  scale: Vector3;
}

export interface RigAnimation {
  name: string;
  /// One entry per frame, each holding one pose per bone.
  frames: BonePose[][];
}

/// Everything an IQM file holds, in the flat arrays the format and the GPU
/// both want.
export interface Rig {
  /// Three floats a vertex. What decides the vertex count.
  positions: Float32Array;
  /// Three a vertex, unit length.
  normals: Float32Array;
  /// Two a vertex.
  texcoords: Float32Array;
  /// Four a vertex: which bones move it. Up to four, and a weight of zero
  /// makes the index beside it irrelevant.
  boneIndices: Uint8Array;
  /// Four a vertex, `0` to `255`, summing to 255 across the four.
  boneWeights: Uint8Array;
  /// Three a triangle, counter-clockwise as raylib will draw them.
  triangles: Uint16Array;
  bones: RigBone[];
  animations: RigAnimation[];
}

// IQM's own numbering for a vertex array's meaning and its element type.
const VA_POSITION = 0;
const VA_TEXCOORD = 1;
const VA_NORMAL = 2;
const VA_BLENDINDEXES = 4;
const VA_BLENDWEIGHTS = 5;
const FMT_UBYTE = 1;
const FMT_FLOAT = 7;

/// Every name is a 32-byte slot, because raylib copies 32 bytes out of the
/// table whatever the string's length: a shorter one at the end of a tightly
/// packed table is a read past the file.
const NAME_SLOT = 32;

const HEADER_BYTES = 124;
const MESH_BYTES = 24;
const VERTEX_ARRAY_BYTES = 20;
const JOINT_BYTES = 48;
const POSE_BYTES = 88;
const ANIM_BYTES = 20;

/// The ten channels of a pose, in the order IQM stores them: translation,
/// rotation, scale.
const CHANNELS = 10;

/// A rig as the bytes of an IQM file, ready for `writeFileSync` and
/// `Model.load`.
export function iqm(rig: Rig, framerate = 30): Uint8Array {
  const vertexCount = rig.positions.length / 3;
  const triangleCount = rig.triangles.length / 3;
  const boneCount = rig.bones.length;

  // The name table: one empty string first, so anything unnamed can point at
  // offset zero, then a slot per name.
  const names: string[] = [""];
  const boneName = rig.bones.map((b) => take(names, b.name));
  const animName = rig.animations.map((a) => take(names, a.name));
  const textBytes = names.length * NAME_SLOT;

  // Every channel of every bone, as the offset and scale that turn a 16-bit
  // frame value back into a float. A channel that never changes gets a scale
  // of zero, which makes its frame values irrelevant rather than special.
  const frames: BonePose[][] = [];
  for (const anim of rig.animations) for (const f of anim.frames) frames.push(f);
  const offsets = new Float32Array(boneCount * CHANNELS);
  const scales = new Float32Array(boneCount * CHANNELS);
  for (let b = 0; b < boneCount; b++) {
    for (let c = 0; c < CHANNELS; c++) {
      let lo = Infinity;
      let hi = -Infinity;
      for (const frame of frames) {
        const v = channel(frame[b]!, c);
        if (v < lo) lo = v;
        if (v > hi) hi = v;
      }
      if (frames.length === 0) { lo = 0; hi = 0; }
      offsets[b * CHANNELS + c] = lo;
      scales[b * CHANNELS + c] = hi > lo ? (hi - lo) / 65535 : 0;
    }
  }
  const frameChannels = boneCount * CHANNELS;

  // The layout. Every section starts on a four-byte boundary, which every
  // section length here already is.
  let at = HEADER_BYTES;
  const ofsText = at; at += textBytes;
  const ofsMeshes = at; at += MESH_BYTES;
  const ofsVertexArrays = at; at += 5 * VERTEX_ARRAY_BYTES;
  const ofsPositions = at; at += vertexCount * 3 * 4;
  const ofsTexcoords = at; at += vertexCount * 2 * 4;
  const ofsNormals = at; at += vertexCount * 3 * 4;
  const ofsBoneIndices = at; at += vertexCount * 4;
  const ofsBoneWeights = at; at += vertexCount * 4;
  const ofsTriangles = at; at += triangleCount * 3 * 4;
  const ofsJoints = at; at += boneCount * JOINT_BYTES;
  const ofsPoses = at; at += boneCount * POSE_BYTES;
  const ofsAnims = at; at += rig.animations.length * ANIM_BYTES;
  const ofsFrames = at; at += frames.length * frameChannels * 2;
  const total = at;

  const out = new Uint8Array(total);
  const u32 = new Uint32Array(out.buffer);
  const i32 = new Int32Array(out.buffer);
  const f32 = new Float32Array(out.buffer);
  const u16 = new Uint16Array(out.buffer);

  // ---------------------------------------------------------------- header
  //
  // "INTERQUAKEMODEL" and the NUL after it: raylib compares all sixteen bytes.
  const magic = "INTERQUAKEMODEL";
  for (let i = 0; i < magic.length; i++) out[i] = magic.charCodeAt(i);
  const head = [
    2, total, 0,                                    // version, size, flags
    textBytes, ofsText,
    1, ofsMeshes,                                   // one mesh
    5, vertexCount, ofsVertexArrays,
    triangleCount, ofsTriangles, 0,                 // no adjacency
    boneCount, ofsJoints,
    boneCount, ofsPoses,
    rig.animations.length, ofsAnims,
    frames.length, frameChannels, ofsFrames, 0,     // no bounds
    0, 0,                                           // no comment
    0, 0,                                           // no extensions
  ];
  for (let i = 0; i < head.length; i++) u32[4 + i] = head[i]!;

  // ------------------------------------------------------------ the strings
  for (let i = 0; i < names.length; i++) {
    const s = names[i]!;
    for (let j = 0; j < s.length && j < NAME_SLOT - 1; j++) {
      out[ofsText + i * NAME_SLOT + j] = s.charCodeAt(j) & 0x7f;
    }
  }

  // ------------------------------------------------- the mesh and its arrays
  //
  // One mesh over the whole vertex range. The material name is the empty
  // string: raylib will look for a texture beside the file, not find one, and
  // leave the map empty for the program to fill in.
  const mesh = ofsMeshes / 4;
  u32[mesh] = 0;                  // name
  u32[mesh + 1] = 0;              // material
  u32[mesh + 2] = 0;              // first vertex
  u32[mesh + 3] = vertexCount;
  u32[mesh + 4] = 0;              // first triangle
  u32[mesh + 5] = triangleCount;

  const arrays = [
    [VA_POSITION, FMT_FLOAT, 3, ofsPositions],
    [VA_TEXCOORD, FMT_FLOAT, 2, ofsTexcoords],
    [VA_NORMAL, FMT_FLOAT, 3, ofsNormals],
    [VA_BLENDINDEXES, FMT_UBYTE, 4, ofsBoneIndices],
    [VA_BLENDWEIGHTS, FMT_UBYTE, 4, ofsBoneWeights],
  ];
  for (let i = 0; i < arrays.length; i++) {
    const a = arrays[i]!;
    const w = (ofsVertexArrays + i * VERTEX_ARRAY_BYTES) / 4;
    u32[w] = a[0]!;               // type
    u32[w + 1] = 0;               // flags
    u32[w + 2] = a[1]!;           // format
    u32[w + 3] = a[2]!;           // components
    u32[w + 4] = a[3]!;           // offset
  }

  f32.set(rig.positions, ofsPositions / 4);
  f32.set(rig.texcoords, ofsTexcoords / 4);
  f32.set(rig.normals, ofsNormals / 4);
  out.set(rig.boneIndices, ofsBoneIndices);
  out.set(rig.boneWeights, ofsBoneWeights);

  // Back to front: `LoadIQM` reads a triangle's indices in reverse, so what is
  // written here reversed arrives the way round it was meant.
  for (let t = 0; t < triangleCount; t++) {
    const w = ofsTriangles / 4 + t * 3;
    u32[w] = rig.triangles[t * 3 + 2]!;
    u32[w + 1] = rig.triangles[t * 3 + 1]!;
    u32[w + 2] = rig.triangles[t * 3]!;
  }

  // ----------------------------------------------------------- the skeleton
  for (let b = 0; b < boneCount; b++) {
    const bone = rig.bones[b]!;
    const w = (ofsJoints + b * JOINT_BYTES) / 4;
    u32[w] = boneName[b]! * NAME_SLOT;
    i32[w + 1] = -1;              // every bone is a root; see the top of this file
    f32[w + 2] = bone.rest.x;
    f32[w + 3] = bone.rest.y;
    f32[w + 4] = bone.rest.z;
    f32[w + 5] = 0;               // rotation, as the identity quaternion
    f32[w + 6] = 0;
    f32[w + 7] = 0;
    f32[w + 8] = 1;
    f32[w + 9] = 1;               // scale
    f32[w + 10] = 1;
    f32[w + 11] = 1;
  }

  // ------------------------------------------------------------- the poses
  for (let b = 0; b < boneCount; b++) {
    const w = (ofsPoses + b * POSE_BYTES) / 4;
    i32[w] = -1;
    u32[w + 1] = 0x3ff;           // all ten channels come from the frames
    for (let c = 0; c < CHANNELS; c++) {
      f32[w + 2 + c] = offsets[b * CHANNELS + c]!;
      f32[w + 2 + CHANNELS + c] = scales[b * CHANNELS + c]!;
    }
  }

  // --------------------------------------------------- the animations
  let first = 0;
  for (let a = 0; a < rig.animations.length; a++) {
    const anim = rig.animations[a]!;
    const w = (ofsAnims + a * ANIM_BYTES) / 4;
    u32[w] = animName[a]! * NAME_SLOT;
    u32[w + 1] = first;
    u32[w + 2] = anim.frames.length;
    f32[w + 3] = framerate;
    u32[w + 4] = 0;               // not looping, which raylib does not read
    first += anim.frames.length;
  }

  // A frame is every channel of every bone in order, quantised into the range
  // its offset and scale describe.
  for (let f = 0; f < frames.length; f++) {
    const frame = frames[f]!;
    for (let b = 0; b < boneCount; b++) {
      for (let c = 0; c < CHANNELS; c++) {
        const scale = scales[b * CHANNELS + c]!;
        const v = scale > 0
          ? Math.round((channel(frame[b]!, c) - offsets[b * CHANNELS + c]!) / scale)
          : 0;
        u16[ofsFrames / 2 + f * frameChannels + b * CHANNELS + c] =
          v < 0 ? 0 : (v > 65535 ? 65535 : v);
      }
    }
  }

  return out;
}

/// One of a pose's ten channels, in IQM's order.
function channel(p: BonePose, c: number): number {
  if (c === 0) return p.translation.x;
  if (c === 1) return p.translation.y;
  if (c === 2) return p.translation.z;
  if (c === 3) return p.rotation.x;
  if (c === 4) return p.rotation.y;
  if (c === 5) return p.rotation.z;
  if (c === 6) return p.rotation.w;
  if (c === 7) return p.scale.x;
  if (c === 8) return p.scale.y;
  return p.scale.z;
}

function take(names: string[], name: string): number {
  const at = names.indexOf(name);
  if (at >= 0) return at;
  names.push(name);
  return names.length - 1;
}

/// A quaternion turning about an axis, in degrees.
export function turn(axis: Vector3, degrees: number): Vector4 {
  const half = (degrees * Math.PI) / 360;
  const s = Math.sin(half);
  const n = axis.normalize();
  return new Vector4(n.x * s, n.y * s, n.z * s, Math.cos(half));
}

// --------------------------------------------------------------- a creature

export interface WormOptions {
  /// How many bones, and so how many joints the wave has. Each is the centre
  /// of one span of the body.
  bones?: number;
  /// Vertices around the tube. Eight is chunky and twenty-four is smooth.
  sides?: number;
  /// Rings along it. More than bones, so the weights blend across a span.
  rings?: number;
  height?: number;
  radius?: number;
  /// Frames in each animation. The playhead runs between them, so twenty-four
  /// is smooth at any frame rate.
  frames?: number;
}

/// A tapered tube on a flat skeleton, with two animations: a travelling wave
/// along its length and a coil about its own axis.
///
/// Both are what a demo wants from a rig -- the vertices visibly leave their
/// bind pose, and the two differ enough that blending between them shows -- and
/// neither needs an artist.
export function worm(opts: WormOptions = {}): Rig {
  const bones = opts.bones ?? 5;
  const sides = opts.sides ?? 12;
  const rings = opts.rings ?? 17;
  const height = opts.height ?? 4;
  const radius = opts.radius ?? 0.5;
  const frameCount = opts.frames ?? 24;

  const vertexCount = rings * sides;
  const positions = new Float32Array(vertexCount * 3);
  const normals = new Float32Array(vertexCount * 3);
  const texcoords = new Float32Array(vertexCount * 2);
  const boneIndices = new Uint8Array(vertexCount * 4);
  const boneWeights = new Uint8Array(vertexCount * 4);

  // The bones sit evenly up the body, and a vertex is shared between the two
  // nearest so a bend is smooth rather than hinged.
  const span = height / (bones - 1);
  for (let r = 0; r < rings; r++) {
    const t = r / (rings - 1);
    const y = t * height;
    // Fattest a third of the way up, tapering to a point at the tail.
    const rr = radius * (0.35 + 0.9 * Math.sin(Math.PI * (0.15 + 0.7 * t)));
    const b = Math.min(Math.floor(y / span), bones - 2);
    const mix = Math.min(Math.max(y / span - b, 0), 1);
    for (let s = 0; s < sides; s++) {
      const a = (s / sides) * Math.PI * 2;
      const i = r * sides + s;
      positions[i * 3] = Math.cos(a) * rr;
      positions[i * 3 + 1] = y;
      positions[i * 3 + 2] = Math.sin(a) * rr;
      normals[i * 3] = Math.cos(a);
      normals[i * 3 + 1] = 0;
      normals[i * 3 + 2] = Math.sin(a);
      texcoords[i * 2] = s / sides;
      texcoords[i * 2 + 1] = t;
      boneIndices[i * 4] = b;
      boneIndices[i * 4 + 1] = b + 1;
      // Whole bytes summing to 255, because raylib divides each by 255 and a
      // pair that sums to 254 is a vertex that shrinks towards the origin.
      const w = Math.round(mix * 255);
      boneWeights[i * 4] = 255 - w;
      boneWeights[i * 4 + 1] = w;
    }
  }

  const triangles = new Uint16Array((rings - 1) * sides * 6);
  let n = 0;
  for (let r = 0; r < rings - 1; r++) {
    for (let s = 0; s < sides; s++) {
      const s1 = (s + 1) % sides;
      const a = r * sides + s;
      const b = (r + 1) * sides + s;
      const c = r * sides + s1;
      const d = (r + 1) * sides + s1;
      triangles[n++] = a; triangles[n++] = b; triangles[n++] = c;
      triangles[n++] = b; triangles[n++] = d; triangles[n++] = c;
    }
  }

  const rest: Vector3[] = [];
  for (let b = 0; b < bones; b++) rest.push(new Vector3(0, b * span, 0));
  const skeleton: RigBone[] = rest.map((p, i) => ({ name: `spine${i}`, rest: p }));

  const z = new Vector3(0, 0, 1);
  const y = new Vector3(0, 1, 0);
  const one = new Vector3(1, 1, 1);

  // A wave travelling up the body: each bone slides sideways along a sine of
  // its own height, and turns to face the way the curve is going.
  const wave: BonePose[][] = [];
  for (let f = 0; f < frameCount; f++) {
    const phase = (f / frameCount) * Math.PI * 2;
    const pose: BonePose[] = [];
    for (let b = 0; b < bones; b++) {
      const at = rest[b]!;
      const k = 1.6;
      const amp = 1.1 * (b / (bones - 1));
      const x = amp * Math.sin(k * at.y - phase);
      const slope = amp * k * Math.cos(k * at.y - phase);
      pose.push({
        translation: new Vector3(x, at.y, 0),
        rotation: turn(z, (-Math.atan(slope) * 180) / Math.PI),
        scale: one,
      });
    }
    wave.push(pose);
  }

  // A coil about its own axis, with a swell running up it, which is a
  // different enough shape that blending the two shows.
  const coil: BonePose[][] = [];
  for (let f = 0; f < frameCount; f++) {
    const phase = (f / frameCount) * Math.PI * 2;
    const pose: BonePose[] = [];
    for (let b = 0; b < bones; b++) {
      const at = rest[b]!;
      const swell = 1 + 0.35 * Math.sin(phase - b * 0.9);
      pose.push({
        translation: at,
        rotation: turn(y, 70 * (b / (bones - 1)) * Math.sin(phase)),
        scale: new Vector3(swell, 1, swell),
      });
    }
    coil.push(pose);
  }

  return {
    positions, normals, texcoords, boneIndices, boneWeights, triangles,
    bones: skeleton,
    animations: [{ name: "wave", frames: wave }, { name: "coil", frames: coil }],
  };
}
