// `tsllvm:ray`: raylib, whole, in one import.
//
//     import { initWindow, drawFrame, drawText, clearBackground, RAYWHITE, BLACK }
//       from "tsllvm:ray";
//
//     initWindow(800, 450, "hello");
//     await drawFrame(() => {
//       clearBackground(RAYWHITE);
//       drawText("it draws", 190, 200, 20, BLACK);
//     });
//
// Everything raylib 6.1 has: 566 of its 617 entry points generated straight
// from `raylib.h`, 23 more written by hand where the C shape had no TypeScript
// shape, 90 accessors on the structs it keeps behind a handle, and 29 declared
// and refused by name. `src/api/ray/` is that list; a member this does not have
// is a compile error saying which, never a silent absence.
//
// The names are raylib's own with the first letter lowered, so its
// documentation and its examples read straight across. What changes is the
// types: `Vector2` and `Color` are classes and `a.add(b).scale(0.5)` allocates
// nothing, which is measured in `./math.ts`.
//
// The six surfaces underneath -- `tsllvm:ray/core`, `/shapes`, `/textures`,
// `/text`, `/models`, `/audio` -- are the table this is written over, and they
// are importable too. They take flattened doubles, packed colours and
// `Float64Array` windows, which is what a table can spell. Reach for one when
// this layer is in the way; nothing here is hiding anything.

export * from "./math";
export * from "./types";
export * from "./consts";
export * from "./loop";

export * from "./core";
export * from "./shapes";
export * from "./textures";
export * from "./text";
export * from "./models";
export * from "./audio";
