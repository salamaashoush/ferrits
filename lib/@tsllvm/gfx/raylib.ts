// raylib under its own names, one function per entry point.
//
// This is the layer a raylib example ports onto: `DrawCircleV` is
// `drawCircleV`, `LoadTexture` is `loadTexture`, and the arguments are in the
// order raylib's documentation gives them. Anything written against raylib in
// C, or against one of its C++/Go/Zig bindings, reads across a line at a time.
//
// What a program is usually better off importing is `tsllvm:gfx`, where a
// texture draws itself, a checkbox answers a boolean, and the window is an
// object rather than nine free functions. That layer is written over this one;
// nothing is hidden and neither is a wrapper around the other's back.
//
// The whole of raylib 6.1, rlgl and raygui is here: 778 entry points generated
// straight from the three headers, 37 written by hand where the C shape had no
// TypeScript shape, and 92 accessors on the structs raylib keeps behind a
// handle. A member that is missing is a compile error naming it, and
// `genshim.py` prints the tally on every run rather than leaving it to be
// copied into a comment that goes stale, as these numbers twice did.

export * from "./math";
export * from "./raw/types";
export * from "./raw/consts";
export * from "./loop";

export * from "./raw/core";
export * from "./raw/shapes";
export * from "./raw/textures";
export * from "./raw/text";
export * from "./raw/models";
export * from "./raw/audio";
export * from "./raw/gl";
export * from "./raw/gui";
