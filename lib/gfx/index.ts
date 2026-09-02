// `tsllvm:gfx`: raylib, under TypeScript's own idioms.
//
//     import { window, draw, frame, input, Key, Vector2, RED, RAYWHITE }
//       from "tsllvm:gfx";
//
//     window.open(900, 560, "hello");
//     let at = window.centre;
//     await frame((dt) => {
//       at = at.add(input.direction(Key.A, Key.D, Key.W, Key.S).scale(300 * dt));
//       draw.clear(RAYWHITE);
//       draw.circle(at, 24, RED);
//     });
//
// Everything raylib 6.1, rlgl and raygui can do is reachable: 778 entry points
// generated straight from the three headers, 37 written by hand, 92 accessors
// on the structs raylib keeps behind a handle, and 27 declared and refused by
// name, each with its reason. What this file adds is the shape.
//
// ## What the shape is
//
//   * **The noun comes first.** `texture.draw(at)` rather than
//     `DrawTexture(texture, x, y, tint)`, `window.width` rather than
//     `GetScreenWidth()`, `music.playing` rather than `IsMusicStreamPlaying`.
//   * **What varies goes in a bag.** raylib has five `DrawCircle` functions
//     because C has no optional arguments; here there is one, and rotation,
//     tint, scale and source rectangle are named where they are used.
//   * **A control answers its value.** raygui writes through an `int *`; here
//     `state.on = gui.checkBox(r, "On", state.on)`.
//   * **Nothing allocates on the hot path.** `Vector2` and `Color` are plain
//     classes and `a.add(b).scale(0.5)` compiles to the same code as the raw
//     scalars, which is measured in `./math.ts`. The scratch buffers a struct
//     travels through are at module scope, one each, not one per call.
//   * **A pair that must not be split takes what goes between it.**
//     `camera.view(() => ...)`, `shader.use(() => ...)`,
//     `canvas.render(() => ...)`: an early `return` in the middle cannot leave
//     the camera pushed or the render target bound.
//
// ## The other two layers
//
// `tsllvm:gfx/raylib` is the same capability under raylib's own C names, one
// function per entry point. That is what a raylib example ports onto, a line
// at a time, and it is generated so it cannot fall behind.
//
// `tsllvm:gfx/raw/core` and its seven siblings are the table underneath both:
// doubles, packed colours, `Float64Array` windows and `i64` handles. Nothing
// is hidden. A binding whose lower half a program may not reach is one it
// cannot escape from when the upper half turns out to be wrong.

// The maths, which is where the chaining lives, and the colours.
export * from "./math";

// The frame loop. `frame` is the one to reach for; see `./loop.ts` for why it
// is paced against the display rather than by a timer, and how it shares the
// thread with promises and sockets.
export { frame, requestAnimationFrame, frameLoop, setFps, setDisplayFps, fps } from "./loop";
export type { FrameFn } from "./loop";

export { window, MonitorInfo } from "./window";
export type { WindowOptions } from "./window";

export { draw } from "./draw";
export type { StrokeOptions, RectOptions, TextOptions } from "./draw";

export { input, mouse, touch, pad, Gamepad } from "./input";
export { Key, Mouse, Pad, PadAxis } from "./keys";

export {
  Texture, Image, Canvas, Font, Shader, DEFAULT_VERTEX, DEFAULT_FRAGMENT,
} from "./assets";
export type { DrawTextureOptions, FontOptions } from "./assets";

export { audio, Sound, Music, Wave, Stream } from "./sound";
export type { PlayOptions } from "./sound";

export {
  Camera, Camera3D, Model, Mesh, Material, Animation, VrStereo, draw3d,
  collide3d, Projection,
} from "./scene";
export type { DrawModelOptions, MeshData } from "./scene";

// rlgl, raylib's own OpenGL abstraction, under the same shape: the pairs take
// what goes between them and the state is a property. What a render pass this
// layer has no call for is written with.
export { gl, Primitive, MatrixStack, Attachment, AttachmentKind } from "./gl";

export { gui, TextBuffer, Result } from "./gui";

export { files } from "./files";
export type { TextResult, ValueResult, DropdownResult, ListResult, TabResult } from "./gui";

// The plain structs raylib carries that this layer does not wrap in a class of
// its own: `Ray`, `BoundingBox`, `RayCollision`, `NPatchInfo`, `Transform`.
// The plain structs raylib carries that this layer does not wrap in a class of
// its own. `Wave`, `Sound`, `Music`, `Texture`, `Image`, `Font`, `Shader`,
// `Model`, `Mesh` and `RenderTexture` are deliberately **not** here: each has a
// class above it, and re-exporting the raw one under the same name would
// shadow it. `examples/gfx/tetris.ts` is what caught that -- it calls
// `Wave.fromMemory`, which the raw struct does not have.
export {
  Ray, BoundingBox, RayCollision, NPatchInfo, Transform, MaterialMap,
  AutomationEvent, AutomationEventList, VrDeviceInfo, VrStereoConfig,
  GlyphInfo, ModelAnimation, ModelSkeleton, BoneInfo, FilePathList,
} from "./raw/types";

// raylib's enumerations, for the arguments that are one: pixel formats,
// texture filters, blend modes, camera modes, shader uniform types.
export * from "./raw/consts";

// And every generated entry point under its own name, so this import is the
// whole of raylib, rlgl and raygui rather than a selection: whatever the
// shaped layer above has no opinion about is still here. See `./all.ts`.
export * from "./all";
