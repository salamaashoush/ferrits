#!/usr/bin/env python3
"""Writes every half of `ferrits:raylib` from `raylib.h`.

raylib passes structs by value: of its 617 entry points more than half take or
return one, over 35 struct types. The runtime table's whole vocabulary is
`ptr`, `double`, `i64` and `void`, so it cannot spell that, and a hand-written
shim would be 600 wrappers to re-derive by hand on every raylib update. This
reads the header instead and writes all of it from one parse, so the halves
cannot disagree about arity:

    runtime/raygen.c    the C wrappers
    crates/ferrits/src/rt/raylib.rs       what the compiler may call, and with what signature
    crates/ferrits/src/api/raylib.rs      what a program may call, and how it lowers
    lib/@ferrits/raylib/types.ts    the structs raylib carries, as classes
    lib/@ferrits/raylib/gen.ts      the TypeScript over the table, in raylib's own names
    lib/@ferrits/raylib/consts.ts   the enumerations, as const objects

Run it from anywhere:  python3 runtime/vendor/raylib/genshim.py

## The marshalling, which is the whole design

A struct is a **value** where every leaf is arithmetic, and a **handle**
otherwise.

  * A value struct of eight leaves or fewer is **flattened** into scalar
    arguments, so `DrawCircleV(Vector2, float, Color)` takes four. This is the
    hot path -- a draw call per sprite per frame goes through it -- and
    flattened arguments arrive in registers where a pointer would be a load.
  * A larger one travels as a **`Float64Array` window**. `Matrix` is sixteen
    floats and `VrStereoConfig` seventy-six; those are buffers, not registers.
    `f64` rather than `f32` because these structs mix `int` and `float` fields
    and a double holds either exactly.
  * A `T *` to a value struct is an in-out window where raylib means one
    struct (`UpdateCamera`, `GenTextureMipmaps`) and a `Float32Array` where it
    means an array of them. Vector2, Vector3, Matrix and Rectangle are float
    all the way down, so an array of them *is* a run of floats and nothing is
    converted at the boundary.
  * A value struct **returned** is written into a trailing `Float64Array`. The
    TypeScript side keeps scratch windows at module scope and reads the fields
    back out, so a `Vector2` answer allocates on neither side.
  * `Color` is the one special case and it earns it: four bytes packed into one
    `i64` as **0xRRGGBBAA**, both directions. 176 parameters and 12 returns are
    a `Color`, and packed makes each one register rather than four.
    `lib/@ferrits/math/colors.ts` writes the same order; that pair is what `Color.rgba`
    means, and getting it backwards is a bug you chase through rendered output.
  * A handle struct is `RL_MALLOC`'d by the wrapper and travels as an `i64`
    pointer. `Image`, `Font`, `Model`, `Mesh`, `Shader`, `Sound` and the rest
    hold pointers of their own, so they could not go through a register
    anyway; raylib's own API is `LoadX`/`UnloadX` and this keeps it.
  * `const char *` is a `TsString`, read with `tsi_cstr`. A `char *` answer is
    copied into a string and then freed, because raylib's non-const `char *`
    returns are the caller's to free and its `const char *` ones point into
    static buffers that must not be.

Anything this cannot express is declared `Todo`, by name, and nothing else is
emitted for it. That is the contract: a gap is a sentence naming the member,
never a member that silently is not there. `HAND` below is how one stops being
a `Todo` -- the helper is written by hand in `runtime/gfx.c` and its line here
says what it takes, so regenerating never loses the hand work and `abi-check`
still holds both ends together.
"""

import os
import re
import sys

PKG_ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), "..", ".."))
HEADER = os.path.join(PKG_ROOT, "vendor", "raylib", "raylib.h")
RLGL = os.path.join(PKG_ROOT, "vendor", "raylib", "rlgl.h")
RAYGUI = os.path.join(PKG_ROOT, "vendor", "raygui", "raygui.h")

# The six raylib splits by capability, then the two libraries raylib ships
# beside itself.
#
#   `gl`  is rlgl, raylib's own OpenGL abstraction. It is already compiled in
#         -- raylib draws through it -- and binding it is what lets a program
#         write a custom render pass: `rlBegin`, `rlVertex3f`, matrix stacks,
#         framebuffers, instanced draws. 163 entry points and only 16 of them
#         touch a struct, so it is the easiest half of this whole binding.
#   `gui` is raygui, the immediate-mode UI. 61 controls, one header, and the
#         reason a tool with a properties panel is a hundred lines here.
#
# raymath is deliberately *not* one of these. It is `static inline` in C, so a
# binding would be a call where `lib/@ferrits/math/linear.ts` is inlined and escape-
# analysed to nothing; the TypeScript is faster as well as nicer.
#
# rpng, rini and rres are not bound either. PNG chunk editing, INI files and a
# resource-pack format are all things `node:fs`, `node:zlib` and `JSON` already
# do here, and better: a binding would be a second answer to a question this
# runtime already answers.
MODULES = ["core", "shapes", "textures", "text", "models", "audio", "gl", "gui"]

# Which header each module's declarations come from, and what the wrapper unit
# has to include to see them.
HEADERS = [
    (HEADER, None, "RLAPI"),
    (RLGL, "gl", "RLAPI"),
    (RAYGUI, "gui", "RAYGUIAPI"),
]

# --------------------------------------------------------------------- types

ALIAS = {
    "Camera": "Camera3D",
    "Texture2D": "Texture",
    "TextureCubemap": "Texture",
    "RenderTexture2D": "RenderTexture",
    "Quaternion": "Vector4",
}

INTS = {
    "int", "unsigned int", "long", "unsigned long", "short", "unsigned short",
    "char", "unsigned char", "signed char", "bool", "size_t", "long long",
    "unsigned long long",
}
FLOATS = {"float", "double"}

FLATTEN_MAX = 8

PTR_ELEM = {
    "void": ("Bytes", "unsigned char"),
    # `bool *checked` is raygui's in-out for a checkbox and a toggle. `bool` is
    # one byte, so a `Uint8Array` is exactly it and nothing converts.
    "bool": ("Bytes", "bool"),
    "unsigned char": ("Bytes", "unsigned char"),
    "float": ("Prim<F32>", "float"),
    "int": ("Prim<I32>", "int"),
    "unsigned int": ("Prim<U32>", "unsigned int"),
    "short": ("Prim<I16>", "short"),
    "unsigned short": ("Prim<U16>", "unsigned short"),
}

TS_ARRAY = {
    "Bytes": "Uint8Array", "Prim<F32>": "Float32Array", "Prim<I32>": "Int32Array",
    "Prim<U32>": "Uint32Array", "Prim<I16>": "Int16Array",
    "Prim<U16>": "Uint16Array", "Prim<F64>": "Float64Array",
}

SLICE_C = {
    "Bytes": ("uint8_t", "u8_slice"),
    "Prim<F32>": ("float", "f32_slice"),
    "Prim<I32>": ("int32_t", "i32_slice"),
    "Prim<U32>": ("uint32_t", "u32_slice"),
    "Prim<I16>": ("int16_t", "i16_slice"),
    "Prim<U16>": ("uint16_t", "u16_slice"),
    "Prim<F64>": ("double", "f64_slice"),
}

TS_KEYWORDS = {
    "default", "delete", "in", "export", "import", "class", "function",
    "return", "var", "let", "const", "new", "void", "typeof", "switch",
    "case", "break", "continue", "do", "while", "for", "if", "else",
    "try", "catch", "finally", "throw", "with", "this", "super", "enum",
    "extends", "implements", "interface", "package", "private", "protected",
    "public", "static", "yield", "await",
}

def ts_ident(name):
    return name + "_" if name in TS_KEYWORDS else name

RUST_KEYWORDS = {
    "as", "break", "const", "continue", "crate", "dyn", "else", "enum",
    "extern", "false", "fn", "for", "if", "impl", "in", "let", "loop", "match",
    "mod", "move", "mut", "pub", "ref", "return", "self", "static", "struct",
    "super", "trait", "true", "type", "unsafe", "use", "where", "while",
    "async", "await", "box", "do", "final", "macro", "override", "priv",
    "try", "typeof", "unsized", "virtual", "yield", "abstract", "become", "gen",
}

# The math types are hand-written in `lib/@ferrits/math/`, because chaining is
# what makes them worth having and a generator has nothing to say about
# `a.add(b).scale(0.5)`. Everything else raylib carries is generated.
HAND_TS = {"Vector2", "Vector3", "Vector4", "Matrix", "Color", "Rectangle"}

# ------------------------------------------------------------------ failures

# What a loader answers when it did not load, so the wrapper throws naming the
# call rather than handing back a null the program dereferences three calls
# later.
FAILS = {
    "Image": "r.data == NULL",
    "Texture": "r.id == 0",
    "RenderTexture": "r.id == 0",
    "Font": "r.glyphCount == 0",
    "Model": "r.meshCount == 0",
    "Shader": "r.id == 0",
    "Wave": "r.data == NULL",
    "Sound": "r.frameCount == 0",
    "Music": "r.ctxData == NULL",
    "AudioStream": "r.buffer == NULL",
}

# The `char *` answers the caller owns, which is the whole of the list: every
# other one in raylib points into a `static char buffer[MAX_TEXT_BUFFER_LENGTH]`
# that the next call overwrites. `const` does not say which is which -- master
# has `char *TextJoin` answering the static buffer -- so the ownership is
# written down and the default is to copy and free nothing. A leak would be
# survivable; freeing a static buffer is not.
OWNED = {
    "LoadFileText", "LoadUTF8", "EncodeDataBase64",
    "TextReplaceAlloc", "TextReplaceBetweenAlloc", "TextInsertAlloc",
}

# The calls it applies to. A generator cannot tell a loader from a getter, and
# guessing by name would make `GetFontDefault` throw before a window exists.
LOADERS = {
    "LoadImage", "LoadImageRaw", "LoadImageAnim", "LoadImageAnimFromMemory",
    "LoadImageFromMemory", "LoadImageFromTexture", "LoadImageFromScreen",
    "LoadTexture", "LoadTextureFromImage", "LoadTextureCubemap",
    "LoadRenderTexture", "LoadFont", "LoadFontEx", "LoadFontFromImage",
    "LoadFontFromMemory", "LoadModel", "LoadModelFromMesh", "LoadShader",
    "LoadShaderFromMemory", "LoadWave", "LoadWaveFromMemory", "LoadSound",
    "LoadSoundFromWave", "LoadSoundAlias", "LoadMusicStream",
    "LoadMusicStreamFromMemory", "LoadAudioStream",
}

# What must not be bound as it stands, and why. Each becomes a `Todo`, so a
# program reaching one is told by name rather than finding nothing there.
#
# The `Unload*` group is the important half: their parameter is memory raylib
# allocated, and the wrapper for the matching loader already copied it into a
# value this runtime counts. Binding them would hand `free` a pointer into a
# `TsString` or a `TsArray`, which is a heap corruption rather than an error.
DENY = {
    "MemAlloc": "a TypeScript program has no raw pointer to hold",
    "MemRealloc": "a TypeScript program has no raw pointer to hold",
    "MemFree": "a TypeScript program has no raw pointer to free",
    "UnloadFileText": "`loadFileText` answers a string this runtime owns",
    "UnloadUTF8": "`loadUTF8` answers a string this runtime owns",
    "UnloadCodepoints": "`loadCodepoints` answers an `Int32Array` this runtime owns",
    "UnloadImageColors": "`loadImageColors` answers a `Uint8Array` this runtime owns",
    "UnloadImagePalette": "`loadImagePalette` answers a `Uint8Array` this runtime owns",
    "UnloadTextLines": "`loadTextLines` answers strings this runtime owns",
    "UnloadWaveSamples": "`loadWaveSamples` answers a `Float32Array` this runtime owns",
    "SetTraceLogCallback": "raylib hands it a `va_list`, which has no TypeScript shape",
    "SetLoadFileDataCallback": "raylib calls it while loading, from paths that must not run TypeScript",
    "SetSaveFileDataCallback": "raylib calls it while saving, from paths that must not run TypeScript",
    "SetLoadFileTextCallback": "raylib calls it while loading, from paths that must not run TypeScript",
    "SetSaveFileTextCallback": "raylib calls it while saving, from paths that must not run TypeScript",
    "SetAudioStreamCallback": "miniaudio calls it on its own thread; `updateAudioStream` is the pull-shaped path",
    "AttachAudioStreamProcessor": "miniaudio calls it on its own thread",
    "DetachAudioStreamProcessor": "miniaudio calls it on its own thread",
    "AttachAudioMixedProcessor": "miniaudio calls it on its own thread",
    "DetachAudioMixedProcessor": "miniaudio calls it on its own thread",
    "GetWindowHandle": "the native handle is a pointer nothing here can use",
    "TraceLog": "variadic; `traceLogMessage` takes the formatted text",
    "TextFormat": "variadic; a template literal is what TypeScript formats with",
    "UnloadModelAnimations": "`loadModelAnimations` answers boxed animations; unload them one at a time",
    "UnloadDroppedFiles": "`loadDroppedFiles` answers strings this runtime owns",
    "UnloadDirectoryFiles": "`loadDirectoryFiles` answers strings this runtime owns",
}


# ---------------------------------------------------------------- hand-work

class Hand:
    """A member whose helper is written by hand in `runtime/gfx.c`.

    Each is something the marshalling cannot say: an out-parameter that is
    really a length, a `char **` that is really an array of strings, a
    returned buffer whose size only raylib knows. The line carries both
    signatures, so regenerating never loses them and `abi-check` still holds
    the two ends together.
    """

    def __init__(self, module, member, api, ret, rt_ret, rt_params, ts, doc=""):
        self.module, self.member = module, member
        self.api, self.ret = api, ret
        self.rt_ret, self.rt_params = rt_ret, rt_params
        self.ts, self.doc = ts, doc


HAND = {
    # The window and the audio device, whose failure a program can act on and
    # whose teardown has to survive a throw. `runtime/gfx.c` registers the
    # `atexit` that closes both, for the same reason `runtime/tui.c` does: a
    # program that throws past its own `closeWindow` otherwise leaves a window
    # up and, on X11, a grabbed pointer.
    "InitWindow": Hand(
        "core", "initWindow", ["Num", "Num", "Str"], "Void",
        "void", ["i64", "i64", "ptr"],
        "export function initWindow(width: number, height: number, title: string): void "
        "{ raw.initWindow(width, height, title); }"),
    "CloseWindow": Hand(
        "core", "closeWindow", [], "Void", "void", [],
        "export function closeWindow(): void { raw.closeWindow(); }"),
    # The default font, boxed once. `GetFontDefault` answers the same struct
    # on every call, and a box per call was a malloc, a registry insert and a
    # leak on every label drawn without a font.
    "GetFontDefault": Hand(
        "text", "getFontDefault", [], "Num", "i64", [],
        "export function getFontDefault(): Font { return Font.of(raw.getFontDefault()); }"),
    "InitAudioDevice": Hand(
        "audio", "initAudioDevice", [], "Void", "void", [],
        "export function initAudioDevice(): void { raw.initAudioDevice(); }"),
    "CloseAudioDevice": Hand(
        "audio", "closeAudioDevice", [], "Void", "void", [],
        "export function closeAudioDevice(): void { raw.closeAudioDevice(); }"),
    # raygui's two list controls that take an array of strings rather than one
    # `;`-separated one, which is what a list built at run time has. The three
    # in-out integers travel as one `Int32Array`: scroll, active, focus.
    "GuiListViewEx": Hand(
        "gui", "guiListViewEx",
        ["Num", "Num", "Num", "Num", "[Str]", "(Prim<I32>)"], "Num",
        "i32", ["double", "double", "double", "double", "ptr", "ptr"],
        "export function guiListViewEx(bounds: Rectangle, text: string[], "
        "state: Int32Array): number "
        "{ return raw.guiListViewEx(bounds.x, bounds.y, bounds.width, "
        "bounds.height, text, state); }"),
    "GuiTabBarEx": Hand(
        "gui", "guiTabBarEx",
        ["Num", "Num", "Num", "Num", "[Str]", "(Prim<I32>)"], "Num",
        "i32", ["double", "double", "double", "double", "ptr", "ptr"],
        "export function guiTabBarEx(bounds: Rectangle, text: string[], "
        "state: Int32Array): number "
        "{ return raw.guiTabBarEx(bounds.x, bounds.y, bounds.width, "
        "bounds.height, text, state); }"),
    # The icon set raygui draws from: 512 icons of 16x16 bits, eight words
    # each. A copy, because what a program does with it is read it; the
    # loaders below are what change the set raygui uses.
    "GuiGetIcons": Hand(
        "gui", "guiGetIcons", [], "Prim<U32>", "ptr", [],
        "export function guiGetIcons(): Uint32Array { return raw.guiGetIcons(); }"),
    "GuiLoadIcons": Hand(
        "gui", "guiLoadIcons", ["Str", "Bool"], "[Str]", "ptr", ["ptr", "i32", "ptr"],
        "export function guiLoadIcons(fileName: string, loadIconsName: boolean)"
        ": string[] { return raw.guiLoadIcons(fileName, loadIconsName); }",
        doc="Ops"),
    "GuiLoadIconsFromMemory": Hand(
        "gui", "guiLoadIconsFromMemory", ["Bytes", "Bool"], "[Str]",
        "ptr", ["ptr", "i32", "ptr"],
        "export function guiLoadIconsFromMemory(fileData: Uint8Array, "
        "loadIconsName: boolean): string[] "
        "{ return raw.guiLoadIconsFromMemory(fileData, loadIconsName); }",
        doc="Ops"),
    # rlgl's two readbacks, which is how a program gets pixels off the GPU.
    "rlReadScreenPixels": Hand(
        "gl", "rlReadScreenPixels", ["Num", "Num"], "Bytes", "ptr", ["i64", "i64"],
        "export function rlReadScreenPixels(width: number, height: number)"
        ": Uint8Array { return raw.rlReadScreenPixels(width, height); }"),
    "rlReadTexturePixels": Hand(
        "gl", "rlReadTexturePixels", ["Num", "Num", "Num", "Num"], "Bytes",
        "ptr", ["i64", "i64", "i64", "i64"],
        "export function rlReadTexturePixels(id: number, width: number, "
        "height: number, format: number): Uint8Array "
        "{ return raw.rlReadTexturePixels(id, width, height, format); }"),
    "rlGetShaderLocsDefault": Hand(
        "gl", "rlGetShaderLocsDefault", [], "Prim<I32>", "ptr", [],
        "export function rlGetShaderLocsDefault(): Int32Array "
        "{ return raw.rlGetShaderLocsDefault(); }"),
    # The custom font atlas, in the three steps raylib splits it into. The
    # glyphs stay in one block -- `genImageFontAtlas` reads them as an array --
    # so this is the one loader that answers a base pointer rather than a box
    # per element, and `unloadFontData` is what gives it back.
    "LoadFontData": Hand(
        "text", "loadFontData",
        ["Bytes", "Num", "(Prim<I32>)", "Num", "(Prim<I32>)"], "Num",
        "i64", ["ptr", "i64", "ptr", "i64", "ptr"],
        "export function loadFontData(fileData: Uint8Array, fontSize: number, "
        "codepoints: Int32Array, type: number, outCount: Int32Array): number "
        "{ return raw.loadFontData(fileData, fontSize, codepoints, type, outCount); }"),
    "GenImageFontAtlas": Hand(
        "text", "genImageFontAtlas",
        ["Num", "Num", "Num", "Num", "Num", "(Prim<I32>)"], "Num",
        "i64", ["i64", "i64", "i64", "i64", "i64", "ptr"],
        "export function genImageFontAtlas(glyphs: number, glyphCount: number, "
        "fontSize: number, padding: number, packMethod: number, "
        "outRecs: Int32Array): number "
        "{ return raw.genImageFontAtlas(glyphs, glyphCount, fontSize, padding, "
        "packMethod, outRecs); }"),
    "UnloadFontData": Hand(
        "text", "unloadFontData", ["Num", "Num"], "Void", "void", ["i64", "i64"],
        "export function unloadFontData(glyphs: number, glyphCount: number): void "
        "{ raw.unloadFontData(glyphs, glyphCount); }"),
    # `int *count` out-parameters, answered as the array itself.
    "LoadRandomSequence": Hand(
        "core", "loadRandomSequence", ["Num", "Num", "Num"], "Prim<I32>",
        "ptr", ["i64", "i64", "i64"],
        "export function loadRandomSequence(count: number, min: number, max: number): Int32Array "
        "{ return raw.loadRandomSequence(count, min, max); }"),
    "LoadFileData": Hand(
        "core", "loadFileData", ["Str"], "Bytes", "ptr", ["ptr"],
        "export function loadFileData(fileName: string): Uint8Array "
        "{ return raw.loadFileData(fileName); }"),
    "CompressData": Hand(
        "core", "compressData", ["Bytes"], "Bytes", "ptr", ["ptr"],
        "export function compressData(data: Uint8Array): Uint8Array "
        "{ return raw.compressData(data); }"),
    "DecompressData": Hand(
        "core", "decompressData", ["Bytes"], "Bytes", "ptr", ["ptr"],
        "export function decompressData(data: Uint8Array): Uint8Array "
        "{ return raw.decompressData(data); }"),
    "DecodeDataBase64": Hand(
        "core", "decodeDataBase64", ["Str"], "Bytes", "ptr", ["ptr"],
        "export function decodeDataBase64(text: string): Uint8Array "
        "{ return raw.decodeDataBase64(text); }"),
    "ComputeMD5": Hand(
        "core", "computeMD5", ["Bytes"], "Prim<U32>", "ptr", ["ptr"],
        "export function computeMD5(data: Uint8Array): Uint32Array "
        "{ return raw.computeMD5(data); }"),
    "ComputeSHA1": Hand(
        "core", "computeSHA1", ["Bytes"], "Prim<U32>", "ptr", ["ptr"],
        "export function computeSHA1(data: Uint8Array): Uint32Array "
        "{ return raw.computeSHA1(data); }"),
    "ComputeSHA256": Hand(
        "core", "computeSHA256", ["Bytes"], "Prim<U32>", "ptr", ["ptr"],
        "export function computeSHA256(data: Uint8Array): Uint32Array "
        "{ return raw.computeSHA256(data); }"),
    "ExportImageToMemory": Hand(
        "textures", "exportImageToMemory", ["Num", "Str"], "Bytes",
        "ptr", ["i64", "ptr"],
        "export function exportImageToMemory(image: Image, fileType: string): Uint8Array "
        "{ return raw.exportImageToMemory(image.handle, fileType); }"),
    # `Color *` answers, as the RGBA bytes they are.
    "LoadImageColors": Hand(
        "textures", "loadImageColors", ["Num"], "Bytes", "ptr", ["i64"],
        "export function loadImageColors(image: Image): Uint8Array "
        "{ return raw.loadImageColors(image.handle); }"),
    "LoadImagePalette": Hand(
        "textures", "loadImagePalette", ["Num", "Num"], "Bytes",
        "ptr", ["i64", "i64"],
        "export function loadImagePalette(image: Image, maxPaletteSize: number): Uint8Array "
        "{ return raw.loadImagePalette(image.handle, maxPaletteSize); }"),
    "LoadWaveSamples": Hand(
        "audio", "loadWaveSamples", ["Num"], "Prim<F32>", "ptr", ["i64"],
        "export function loadWaveSamples(wave: Wave): Float32Array "
        "{ return raw.loadWaveSamples(wave.handle); }"),
    "LoadCodepoints": Hand(
        "text", "loadCodepoints", ["Str"], "Prim<I32>", "ptr", ["ptr"],
        "export function loadCodepoints(text: string): Int32Array "
        "{ return raw.loadCodepoints(text); }"),
    # A `FilePathList` is a `char **` and a count, which is a `string[]` here.
    # Answering the strings rather than the struct is what makes
    # `unloadDroppedFiles` a member that does not need to exist.
    "LoadDroppedFiles": Hand(
        "core", "loadDroppedFiles", [], "[Str]", "ptr", ["ptr"],
        "export function loadDroppedFiles(): string[] "
        "{ return raw.loadDroppedFiles(); }", doc="Ops"),
    "LoadDirectoryFiles": Hand(
        "core", "loadDirectoryFiles", ["Str"], "[Str]", "ptr", ["ptr", "ptr"],
        "export function loadDirectoryFiles(dirPath: string): string[] "
        "{ return raw.loadDirectoryFiles(dirPath); }", doc="Ops"),
    "LoadDirectoryFilesEx": Hand(
        "core", "loadDirectoryFilesEx", ["Str", "Str", "Bool"], "[Str]",
        "ptr", ["ptr", "ptr", "i32", "ptr"],
        "export function loadDirectoryFilesEx(basePath: string, filter: string, "
        "scanSubdirs: boolean): string[] "
        "{ return raw.loadDirectoryFilesEx(basePath, filter, scanSubdirs); }",
        doc="Ops"),
    # `char **` both ways.
    "LoadTextLines": Hand(
        "text", "loadTextLines", ["Str"], "[Str]", "ptr", ["ptr", "ptr"],
        "export function loadTextLines(text: string): string[] "
        "{ return raw.loadTextLines(text); }", doc="Ops"),
    "TextSplit": Hand(
        "text", "textSplit", ["Str", "Num"], "[Str]", "ptr", ["ptr", "i64", "ptr"],
        "export function textSplit(text: string, delimiter: number): string[] "
        "{ return raw.textSplit(text, delimiter); }", doc="Ops"),
    "TextJoin": Hand(
        "text", "textJoin", ["[Str]", "Str"], "Str", "ptr", ["ptr", "ptr"],
        "export function textJoin(textList: string[], delimiter: string): string "
        "{ return raw.textJoin(textList, delimiter); }"),
    # Arrays of handles: the base pointer plus one element pointer each, which
    # is what raylib's own `Unload*` takes back.
    "LoadMaterials": Hand(
        "models", "loadMaterials", ["Str"], "[Num]", "ptr", ["ptr"],
        "export function loadMaterials(fileName: string): Material[] "
        "{ return raw.loadMaterials(fileName).map((h) => new Material(h)); }"),
    "LoadModelAnimations": Hand(
        "models", "loadModelAnimations", ["Str"], "[Num]", "ptr", ["ptr"],
        "export function loadModelAnimations(fileName: string): ModelAnimation[] "
        "{ return raw.loadModelAnimations(fileName).map((h) => new ModelAnimation(h)); }"),
    # The formatted half of the two variadics.
    "TraceLog": Hand(
        "core", "traceLogMessage", ["Num", "Str"], "Void", "void", ["i64", "ptr"],
        "export function traceLogMessage(logLevel: number, text: string): void "
        "{ raw.traceLogMessage(logLevel, text); }"),
}

# Members whose helper is not this shim's at all, so no `rt` row is written
# here: it is hand-written where the helper lives.
#
#   (module, member, api params, api ret, helper, doc)
EXTRA_API = [
    ("core", "pumpLoop", ["Num"], "Void", "ts_loop_pump",
     "The event loop, pumped for at most this many milliseconds. This is what "
     "lets a frame loop and the rest of a program share one thread without "
     "either giving anything up: a readable socket wakes it the moment the "
     "byte arrives, a timer due sooner fires on time, and the budget wins "
     "otherwise. A duration rather than a deadline, because `performance.now` "
     "and the loop's own clock count from different moments and an instant "
     "would have to say which. Zero is a drain and nothing else. It is "
     "`runtime/async.c`'s rather than raylib's, and is declared here because "
     "`lib/@ferrits/raylib/loop.ts` is what calls it."),
    ("core", "frameGap", ["Num"], "Promise<Void>", "ts_loop_frame_gap",
     "A deferred frame wait through the shared window scheduler. Native waits "
     "use fractional deadlines without pumping inside this call; browser waits "
     "use the next animation frame. Both leave timers and sockets on the "
     "existing event loop."),
]

class Extra:
    """A member with no raylib entry point behind it.

    `makeFont` assembles a struct raylib assembles by assigning its fields,
    which is not something a C API can be called for; `makeMesh` is the same
    for a mesh a program built. Each carries both signatures, exactly as
    `Hand` does, and `ts` where the default emission -- scalars in, scalar
    out -- cannot spell what it takes.
    """

    def __init__(self, module, member, api, ret, rt_ret, rt_params, cname,
                 doc, ts=None, throws=False):
        self.module, self.member = module, member
        self.api, self.ret = api, ret
        self.rt_ret, self.rt_params = rt_ret, rt_params
        self.cname, self.doc, self.ts = cname, doc, ts
        # A helper that refuses by throwing must not be `nounwind`: LLVM
        # deletes the landing pad of a call it believes cannot unwind, and
        # every release on that pad with it.
        self.throws = throws


EXTRA = [
    Extra("text", "makeFont",
          ["Num", "Num", "Num", "Num", "Num", "Num", "Num", "Num", "Num", "Num"],
          "Num", "i64",
          ["i64", "i64", "i64", "i64", "i64", "i64", "i64", "i64", "i64", "i64"],
          "ts_gfx_make_font",
          "A `Font` from the pieces `loadFontData` and `genImageFontAtlas` "
          "answer. raylib assembles one by assigning its fields, which is not "
          "something a C API can be called for. It takes the glyph and "
          "rectangle arrays over: `unloadFont` frees them and "
          "`unloadFontData` must not also be called."),
    # The default font without the handle: what `draw.text` and
    # `draw.measure` with no font are, in the one call the raw layer makes.
    # raylib's own `DrawText` is this with the position and the spacing
    # rounded to whole pixels.
    Extra("text", "drawTextDefault", ["Str", "Num", "Num", "Num", "Num", "Num"],
          "Void", "void", ["ptr", "double", "double", "double", "double", "i64"],
          "ts_gfx_draw_text_default",
          "`drawTextEx` with the default font, in one call and with no font "
          "handle fetched first.",
          ts="export function drawTextDefault(text: string, position: Vector2, "
             "fontSize: number, spacing: number, tint: Color): void "
             "{ raw.drawTextDefault(text, position.x, position.y, fontSize, "
             "spacing, tint.rgba); }"),
    Extra("text", "measureTextDefault", ["Str", "Num", "Num", "(Prim<F64>)"],
          "Void", "void", ["ptr", "double", "double", "ptr"],
          "ts_gfx_measure_text_default",
          "`measureTextEx` with the default font, in one call.",
          ts="export function measureTextDefault(text: string, fontSize: number, "
             "spacing: number): Vector2 "
             "{ raw.measureTextDefault(text, fontSize, spacing, RW); "
             "return T.readVector2(RW); }"),
    Extra("core", "isWindowOpen", [], "Bool", "i32", [], "ts_gfx_is_window_open",
          "Whether a window is open, which `windowShouldClose` cannot answer "
          "before one is: raylib returns true there and a frame loop written "
          "against it would exit before it started."),
    # The four a `Mesh`, a `Material` and a `ModelAnimation` need to be
    # something other than a handle. raylib's own path to each is to assign a
    # struct field, so there is no entry point to bind.
    Extra("models", "makeMesh",
          ["(Prim<F32>)", "(Prim<F32>)", "(Prim<F32>)", "Bytes", "(Prim<U16>)"],
          "Num", "i64", ["ptr", "ptr", "ptr", "ptr", "ptr"],
          "ts_gfx_make_mesh",
          "A mesh from vertex data a program built, in raylib's own layout: "
          "three floats a position, two a texture coordinate, three a normal, "
          "four bytes a colour, three indices a triangle. The arrays are "
          "copied into blocks raylib owns, so `unloadMesh` gives them back "
          "exactly as it does for a generated mesh, and a length that does "
          "not match the vertex count is refused here rather than read past "
          "on the GPU. Nothing is uploaded yet: `uploadMesh` is that.",
          ts="export function makeMesh(vertices: Float32Array, "
             "texcoords: Float32Array, normals: Float32Array, "
             "colors: Uint8Array, indices: Uint16Array): Mesh "
             "{ return new Mesh(raw.makeMesh(vertices, texcoords, normals, "
             "colors, indices)); }",
          throws=True),
    Extra("models", "unloadModelAnimation", ["Num"], "Void", "void", ["i64"],
          "ts_gfx_unload_model_animation",
          "One animation's keyframe poses, given back. raylib has only "
          "`UnloadModelAnimations`, which takes the contiguous array it "
          "loaded, and `loadModelAnimations` here answers a box per element "
          "so that each can be held on its own. This is that array's unload "
          "for one element, and without it an animation loaded is an "
          "animation leaked.",
          ts="export function unloadModelAnimation(anim: ModelAnimation): void "
             "{ raw.unloadModelAnimation(anim.handle); }"),
    Extra("models", "setMaterialShader", ["Num", "Num"], "Void", "void",
          ["i64", "i64"], "ts_gfx_set_material_shader",
          "The shader a material draws with. raylib's own way of saying it is "
          "`model.materials[0].shader = shader`, and the assignment copies "
          "the `locs` pointer rather than the array: the material unloads the "
          "shader with itself, so what was given must not also be unloaded.",
          ts="export function setMaterialShader(material: Material, "
             "shader: Shader): void "
             "{ raw.setMaterialShader(material.handle, shader.handle); }"),
    Extra("models", "setMaterialMap", ["Num", "Num", "Num", "Num"], "Void",
          "void", ["i64", "i64", "i64", "double"], "ts_gfx_set_material_map",
          "The colour and scalar of one material map. `SetMaterialTexture` is "
          "raylib's call for the texture of one and there is none for the "
          "other two, which a lit material needs: the albedo tint, the "
          "metalness, the roughness. Out of range is refused by name.",
          ts="export function setMaterialMap(material: Material, "
             "mapType: number, color: Color, value: number): void "
             "{ raw.setMaterialMap(material.handle, mapType, color.rgba, value); }",
          throws=True),
]



# ------------------------------------------------------------------- parsing

def strip_block_comments(src):
    return re.sub(r"/\*.*?\*/", "", src, flags=re.S)


def strip_comments(src):
    return re.sub(r"//[^\n]*", "", strip_block_comments(src))


def snake(name):
    out = re.sub(r"(?<=[a-z0-9])(?=[A-Z])", "_", name)
    out = re.sub(r"(?<=[A-Z])(?=[A-Z][a-z])", "_", out)
    return out.lower()


def camel(name):
    return name[0].lower() + name[1:]


def rust_name(name):
    return "r#" + name if name in RUST_KEYWORDS else name


def ident(path):
    return re.sub(r"[^0-9a-zA-Z]+", "_", path).strip("_")


class Struct:
    def __init__(self, name, fields):
        self.name = name
        self.fields = fields
        self.leaves = None
        self.kind = None

    @property
    def all_float(self):
        return self.leaves is not None and all(c in FLOATS for _, c in self.leaves)

    @property
    def windowed(self):
        return self.kind == "value" and len(self.leaves) > FLATTEN_MAX


def parse_structs(body):
    out = {}
    for m in re.finditer(r"typedef struct (\w+)\s*\{(.*?)\}\s*(\w+)\s*;", body, re.S):
        alias, inner = m.group(3), m.group(2)
        fields = []
        for part in inner.split(";"):
            part = " ".join(part.split())
            if not part:
                continue
            fm = re.match(r"((?:unsigned |signed |long |short )*\w+)\s+(.+)$", part)
            if not fm:
                fields.append(("?", part, 1))
                continue
            base, names = fm.groups()
            for one in names.split(","):
                am = re.match(r"(\**)\s*(\w+)\s*(?:\[(\d+)\])?$", one.strip())
                if not am:
                    fields.append(("?", one.strip(), 1))
                    continue
                star, fname, count = am.groups()
                fields.append((base + star, fname, int(count or 1)))
        out[alias] = Struct(alias, fields)
    return out


def classify(structs):
    def leaves(st, prefix, seen):
        if st.name in seen:
            return None
        acc = []
        for ctype, fname, count in st.fields:
            base = ALIAS.get(ctype, ctype)
            if "*" in ctype or ctype == "?":
                return None
            # A `char name[32]` is a string, not thirty-two numbers.
            if count > 1 and base in ("char", "unsigned char"):
                return None
            if base == "Color":
                for i in range(count):
                    acc.append((prefix + fname + (f"[{i}]" if count > 1 else ""),
                                "Color"))
            elif base in structs:
                for i in range(count):
                    idx = prefix + fname + (f"[{i}]" if count > 1 else "")
                    sub = leaves(structs[base], idx + ".", seen | {st.name})
                    if sub is None:
                        return None
                    acc.extend(sub)
            elif base in INTS or base in FLOATS:
                for i in range(count):
                    idx = prefix + fname + (f"[{i}]" if count > 1 else "")
                    acc.append((idx, base))
            else:
                return None
        return acc

    for st in structs.values():
        st.leaves = leaves(st, "", set())
        st.kind = "value" if st.leaves is not None else "handle"


PARAM_RE = re.compile(
    r"^((?:const\s+)?(?:unsigned\s+|signed\s+|long\s+|short\s+)*[\w]+)"
    r"\s*(\**)\s*(\w*)\s*(\[\])?$")

BANNER = {"core": "core", "rgestures": "core", "rcamera": "core",
          "shapes": "shapes", "textures": "textures", "text": "text",
          "models": "models", "audio": "audio"}


def parse_decls(src, fixed=None, marker="RLAPI"):
    out, module = [], fixed or "core"
    pending = ""
    for line in strip_block_comments(src).splitlines():
        bm = re.search(r"\(Module:\s*(\w+)\)", line)
        if bm and fixed is None:
            module = BANNER.get(bm.group(1), module)
        stripped = line.strip()
        if pending:
            stripped = pending + " " + stripped
            pending = ""
        elif not stripped.startswith(marker + " "):
            continue
        else:
            stripped = stripped[len(marker) + 1:]
        # A declaration wrapped over two lines has no `;` on the first.
        head = stripped.split("//")[0].strip()
        if ";" not in head:
            pending = head
            continue
        d = " ".join(head.split(";")[0].split())
        m = re.match(r"(.+?)\s+(\**)(\w+)\s*\((.*)\)$", d)
        if not m:
            continue
        ret, rstar, name, args = m.groups()
        const_ret = "const" in ret
        ret = ret.replace("const ", "").strip()
        args, params, bad = args.strip(), [], False
        if args not in ("void", ""):
            for a in args.split(","):
                pm = PARAM_RE.match(a.strip())
                if not pm:
                    bad = True
                    params.append(("...", "", "va", True))
                    continue
                ty, star, pname, arr = pm.groups()
                const = "const" in ty
                params.append((ty.replace("const ", "").strip(),
                               star + ("*" if arr else ""),
                               pname or f"a{len(params)}", const))
        out.append((module, ret, rstar, const_ret, name, params, bad))
    return out


# ------------------------------------------------------------- the mapping

class Refuse(Exception):
    pass


class Fn:
    def __init__(self, module, ret, rstar, const_ret, name, params, structs):
        self.module, self.name = module, name
        self.cname = "ts_gfx_" + snake(name)
        self.member = rust_name(camel(name))
        self.structs = structs
        self.throws = False
        self.first_handle = None
        self.rt_params, self.api_params, self.c_params = [], [], []
        self.native_params = []
        self.native_ret = "void"
        self.ts_params, self.ts_args, self.ts_pre, self.ts_post = [], [], [], []
        self.call, self.pre, self.post, self.body = [], [], [], []
        self.windows = 0
        self.windowed_names = set()
        self.frees_box = None
        self.map_params(params)
        if name.startswith("Unload") and self.first_handle is not None:
            self.frees_box = self.first_handle
        self.map_ret(ret, rstar, const_ret)

    def st(self, ctype):
        return self.structs.get(ALIAS.get(ctype, ctype))

    def push(self, rt, api, c, name, native_ty=None):
        self.rt_params.append(rt)
        self.api_params.append(api)
        if isinstance(c, tuple):
            # Slice parameter expands to (T *name, size_t name_len)
            elem_c, nty = c
            self.c_params.append(f"{elem_c} *{name}")
            self.c_params.append(f"size_t {name}_len")
            self.native_params.append((ts_ident(name), nty))
        else:
            self.c_params.append(f"{c}{name}" if c.endswith("*") else f"{c} {name}")
            self.native_params.append((ts_ident(name), native_ty))
        return len(self.api_params) - 1

    def window(self):
        n = self.windows
        self.windows += 1
        return f"W{n}"

    # -- parameters ------------------------------------------------------

    def map_params(self, params):
        for ctype, star, pname, const in params:
            if ctype == "...":
                raise Refuse("variadic")
            base = ALIAS.get(ctype, ctype)
            st = self.st(ctype)
            if star == "":
                if base in FLOATS:
                    self.push("double", "Num", "double", pname, "f64")
                    self.call.append(f"({base}){pname}")
                    self.ts_params.append((pname, "number"))
                    self.ts_args.append(pname)
                elif base == "bool":
                    self.push("bool", "Bool", "bool", pname, "bool")
                    self.call.append(pname)
                    self.ts_params.append((pname, "boolean"))
                    self.ts_args.append(pname)
                elif base in INTS:
                    self.push("i64", "Num", "int64_t", pname, "i53")
                    self.call.append(f"({base})({pname})")
                    self.ts_params.append((pname, "number"))
                    self.ts_args.append(pname)
                elif base == "Color":
                    self.push("i64", "Num", "int64_t", pname, "i53")
                    self.call.append(f"tsi_gfx_color({pname})")
                    self.ts_params.append((pname, "Color"))
                    self.ts_args.append(f"{pname}.rgba")
                elif st is not None and st.kind == "value":
                    self.value_in(st, pname)
                elif st is not None:
                    self.push("i64", "Num", "int64_t", pname, "i53")
                    if self.first_handle is None:
                        self.first_handle = pname
                    self.call.append(f"*({st.name} *)(intptr_t){pname}")
                    self.ts_params.append((pname, st.name))
                    self.ts_args.append(f"{pname}.handle")
                else:
                    raise Refuse(f"parameter type {ctype}")
                continue

            if star != "*":
                raise Refuse(f"parameter type {ctype}{star}")
            if base == "char":
                if not const:
                    self.push("ptr", "Bytes", SLICE_C["Bytes"], pname)
                    self.pre.append(f"    (void){pname}_len;")
                    self.call.append(f"(char *){pname}")
                    self.ts_params.append((pname, "Uint8Array"))
                    self.ts_args.append(pname)
                    continue
                self.push("ptr", "Str", "const char *", pname, "cstr")
                self.call.append(pname)
                self.ts_params.append((pname, "string"))
                self.ts_args.append(pname)
            elif st is not None and st.kind == "handle":
                self.push("i64", "Num", "int64_t", pname, "i53")
                if self.first_handle is None:
                    self.first_handle = pname
                self.call.append(f"({st.name} *)(intptr_t){pname}")
                self.ts_params.append((pname, st.name))
                self.ts_args.append(f"{pname}.handle")
            elif st is not None and st.all_float:
                self.push("ptr", "Prim<F32>", SLICE_C["Prim<F32>"], pname)
                self.pre.append(f"    (void){pname}_len;")
                self.call.append(f"({st.name} *)(void *){pname}")
                self.ts_params.append((pname, "Float32Array"))
                self.ts_args.append(pname)
            elif st is not None:
                self.value_ptr(st, pname)
            elif base in PTR_ELEM:
                api, celem = PTR_ELEM[base]
                self.push("ptr", api, SLICE_C[api], pname)
                self.pre.append(f"    (void){pname}_len;")
                self.call.append(f"({celem} *)(void *){pname}")
                self.ts_params.append((pname, TS_ARRAY[api]))
                self.ts_args.append(pname)
            else:
                raise Refuse(f"parameter type {ctype}{star}")

    def value_in(self, st, pname):
        if st.windowed:
            self.push("ptr", "Prim<F64>", SLICE_C["Prim<F64>"], pname)
            self.throws = True
            self.windowed_names.add(st.name)
            self.pre.append(
                f"    {st.name} {pname}_v = tsi_gfx_read_{snake(st.name)}({pname}, {pname}_len);")
            self.call.append(f"{pname}_v")
            w = self.window()
            self.ts_pre.append(f"  T.pack{st.name}({pname}, {w});")
            self.ts_args.append(w)
        else:
            self.pre.append(f"    {st.name} {pname}_v;")
            for path, cty in st.leaves:
                arg = f"{pname}_{ident(path)}"
                is_fl = cty in FLOATS
                self.push("double" if is_fl else "i64", "Num",
                          "double" if is_fl else "int64_t", arg,
                          "f64" if is_fl else "i53")
                if cty == "Color":
                    self.pre.append(f"    {pname}_v.{path} = tsi_gfx_color({arg});")
                    self.ts_args.append(f"{pname}.{ts_read(path)}.rgba")
                else:
                    self.pre.append(f"    {pname}_v.{path} = ({cty}){arg};")
                    self.ts_args.append(f"{pname}.{ts_read(path)}")
            self.call.append(f"{pname}_v")
        self.ts_params.append((pname, st.name))

    def value_ptr(self, st, pname):
        """`T *` where raylib means one struct it may also write back."""
        self.push("ptr", "Prim<F64>", SLICE_C["Prim<F64>"], pname)
        self.throws = True
        self.windowed_names.add(st.name)
        self.pre.append(
            f"    {st.name} {pname}_v = tsi_gfx_read_{snake(st.name)}({pname}, {pname}_len);")
        self.call.append(f"&{pname}_v")
        self.post.append(f"    tsi_gfx_write_{snake(st.name)}({pname}, {pname}_len, {pname}_v);")
        w = self.window()
        self.ts_pre.append(f"  T.pack{st.name}({pname}, {w});")
        self.ts_post.append(f"  T.unpack{st.name}({pname}, {w});")
        self.ts_params.append((pname, st.name))
        self.ts_args.append(w)

    # -- the answer ------------------------------------------------------

    def map_ret(self, ret, rstar, const_ret):
        base = ALIAS.get(ret, ret)
        st = self.st(ret)
        fail = FAILS.get(base) if self.name in LOADERS else None
        if fail is not None:
            self.throws = True
        call = f"{self.name}({', '.join(self.call)})"

        if rstar == "":
            if ret == "void":
                self.rt_ret, self.api_ret, self.ts_ret, self.native_ret = "void", "Void", "void", "void"
                self.c_ret, self.body = "void", [f"    {call};"]
                if self.frees_box:
                    self.body.append(f"    tsi_gfx_unbox({self.frees_box});")
                self.ts_ret_expr = None
            elif base == "bool":
                self.rt_ret, self.api_ret, self.ts_ret, self.native_ret = "bool", "Bool", "boolean", "bool"
                self.c_ret, self.body = "bool", [f"    return {call};"]
                self.ts_ret_expr = "%s"
            elif base in FLOATS:
                self.rt_ret, self.api_ret, self.ts_ret, self.native_ret = "double", "Num", "number", "f64"
                self.c_ret, self.body = "double", [f"    return (double)({call});"]
                self.ts_ret_expr = "%s"
            elif base in INTS:
                self.rt_ret, self.api_ret, self.ts_ret, self.native_ret = "i64", "Num", "number", "i53"
                self.c_ret, self.body = "int64_t", [f"    return (int64_t)({call});"]
                self.ts_ret_expr = "%s"
            elif base == "Color":
                self.rt_ret, self.api_ret, self.ts_ret, self.native_ret = "i64", "Num", "Color", "i53"
                self.c_ret = "int64_t"
                self.body = [f"    return tsi_gfx_color_out({call});"]
                self.ts_ret_expr = "Color.of(%s)"
            elif st is not None and st.kind == "value":
                self.rt_ret, self.api_ret, self.ts_ret, self.native_ret = "void", "Void", st.name, "void"
                self.c_ret = "void"
                self.throws = True
                self.push("ptr", "Prim<F64>", SLICE_C["Prim<F64>"], "out")
                self.windowed_names.add(st.name)
                body = [f"    {st.name} r = {call};"]
                if fail:
                    body.append(f'    if ({fail}) tsi_gfx_fail("{self.name}");')
                body.append(f"    tsi_gfx_write_{snake(st.name)}(out, out_len, r);")
                self.body = body
                self.ts_ret_expr = None
                self.ts_out = st
            elif st is not None:
                self.rt_ret, self.api_ret, self.ts_ret, self.native_ret = "i64", "Num", st.name, "i53"
                self.c_ret = "int64_t"
                self.throws = True
                body = [f"    {st.name} r = {call};"]
                if fail:
                    body.append(f'    if ({fail}) tsi_gfx_fail("{self.name}");')
                body.append("    return tsi_gfx_box(&r, sizeof r);")
                self.body = body
                self.ts_ret_expr = st.name + ".of(%s)"
            else:
                raise Refuse(f"return type {ret}")
        elif rstar == "*" and base == "char":
            self.rt_ret, self.api_ret, self.ts_ret, self.native_ret = "ptr", "Str", "string", "ts_str"
            self.c_ret = "ferrits_str"
            fn = "tsi_gfx_str_owned" if self.name in OWNED else "tsi_gfx_str"
            self.body = [f"    return {fn}({call});"]
            self.ts_ret_expr = "%s"
        else:
            raise Refuse(f"return type {ret}{rstar}")


# ---------------------------------------------------------------- accessors

class Field:
    """One readable, and usually writable, field of a handle struct.

    raylib's `Image` is `{void *data; int width, height, mipmaps, format;}` and
    a program that cannot ask an image its width has not been handed raylib. So
    every scalar field of every handle struct gets a getter and a setter, every
    field that is itself a value struct gets a window pair, and a field that
    points at an array of structs gets an `At` reading one of them.

    What a nested or interior pointer answers is **borrowed**: it points into
    memory the outer handle owns, and `tsi_gfx_unbox` will not free it. That is
    what makes `model.meshes[0]` safe to hold and `unloadMesh` on it merely as
    wrong as it is in C.
    """

    def __init__(self, owner, fname, kind, ctype, member, api, ret, rt_ret,
                 rt_params, c_lines, c_sig, ts):
        self.owner, self.fname, self.kind = owner, fname, kind
        self.ctype, self.member = ctype, member
        self.api, self.ret = api, ret
        self.rt_ret, self.rt_params = rt_ret, rt_params
        self.c_lines, self.c_sig, self.ts = c_lines, c_sig, ts


# Which module each handle struct's accessors belong to, so a program imports
# them from the same place it imported the loader that made one.
FIELD_MODULE = {
    "Image": "textures", "Font": "text", "GlyphInfo": "text",
    "Mesh": "models", "Material": "models", "Model": "models",
    "ModelSkeleton": "models", "ModelAnimation": "models", "Shader": "models",
    "Wave": "audio", "AudioStream": "audio", "Sound": "audio",
    "Music": "audio", "FilePathList": "core", "AutomationEventList": "core",
    "BoneInfo": "models",
}

# A pointer field and the field that says how long it is, where raylib has one.
COUNTED = {
    ("Font", "recs"): "glyphCount",
    ("Font", "glyphs"): "glyphCount",
    ("Model", "meshes"): "meshCount",
    ("Model", "materials"): "materialCount",
    ("Model", "meshMaterial"): "meshCount",
    ("Model", "boneMatrices"): None,
    ("ModelSkeleton", "bones"): "boneCount",
    ("Material", "maps"): None,
    ("AutomationEventList", "events"): "count",
}


def accessors(structs):
    out = {m: [] for m in MODULES}
    for st in sorted((s for s in structs.values() if s.kind == "handle"),
                     key=lambda s: s.name):
        module = FIELD_MODULE.get(st.name)
        if module is None:
            continue
        for ctype, fname, count in st.fields:
            base = ALIAS.get(ctype.replace("*", ""), ctype.replace("*", ""))
            star = "*" in ctype
            sub = structs.get(base)
            cname = f"ts_gfx_get_{snake(st.name)}_{snake(fname)}"
            recv = f"(({st.name} *)(intptr_t)h)"
            if not star and count > 1 and base in ("char", "unsigned char"):
                out[module].append(Field(
                    st.name, fname, "str", base,
                    f"get{st.name}{fname[0].upper()}{fname[1:]}", ["Num"], "Str",
                    "ptr", ["i64"],
                    [f"    return tsi_gfx_str({recv}->{fname});"],
                    f"ferrits_str {cname}(int64_t h)",
                    f"export function get{st.name}{fname[0].upper()}{fname[1:]}"
                    f"(v: {st.name}): string {{ return raw.get{st.name}"
                    f"{fname[0].upper()}{fname[1:]}(v.handle); }}"))
            elif not star and count == 1 and (base in INTS or base in FLOATS):
                rt = "double" if base in FLOATS else "i64"
                cty = "double" if base in FLOATS else "int64_t"
                api_ret = "Bool" if base == "bool" else "Num"
                ts_ret = "boolean" if base == "bool" else "number"
                out[module].append(Field(
                    st.name, fname, "get", base, f"get{st.name}{fname[0].upper()}{fname[1:]}",
                    ["Num"], api_ret, "bool" if base == "bool" else rt, ["i64"],
                    [f"    return ({cty})({recv}->{fname});"]
                    if base != "bool" else
                    [f"    return {recv}->{fname};"],
                    f"{'bool' if base == 'bool' else cty} {cname}(int64_t h)",
                    f"export function get{st.name}{fname[0].upper()}{fname[1:]}"
                    f"(v: {st.name}): {ts_ret} {{ return raw.get{st.name}"
                    f"{fname[0].upper()}{fname[1:]}(v.handle); }}"))
                setter = f"ts_gfx_set_{snake(st.name)}_{snake(fname)}"
                mset = f"set{st.name}{fname[0].upper()}{fname[1:]}"
                out[module].append(Field(
                    st.name, fname, "set", base, mset,
                    ["Num", api_ret], "Void", "void",
                    ["i64", "bool" if base == "bool" else rt],
                    [f"    {recv}->{fname} = ({base})v;"],
                    f"void {setter}(int64_t h, "
                    f"{'bool' if base == 'bool' else cty} v)",
                    f"export function {mset}(o: {st.name}, v: {ts_ret}): void "
                    f"{{ raw.{mset}(o.handle, v); }}"))
            elif not star and count == 1 and sub is not None and sub.kind == "value":
                wset = f"set{st.name}{fname[0].upper()}{fname[1:]}"
                out[module].append(Field(
                    st.name, fname, "winset", base, wset,
                    ["Num", "(Prim<F64>)"], "Void", "void", ["i64", "ptr"],
                    [f"    {recv}->{fname} = tsi_gfx_read_{snake(sub.name)}(v, v_len);"],
                    f"void ts_gfx_set_{snake(st.name)}_{snake(fname)}"
                    f"(int64_t h, const double *v, size_t v_len)",
                    f"export function {wset}(o: {st.name}, v: {sub.name}): void "
                    f"{{ T.pack{sub.name}(v, RW); raw.{wset}(o.handle, RW); }}"))
                out[module].append(Field(
                    st.name, fname, "win", base, f"get{st.name}{fname[0].upper()}{fname[1:]}",
                    ["Num", "(Prim<F64>)"], "Void", "void", ["i64", "ptr"],
                    [f"    tsi_gfx_write_{snake(sub.name)}(out, out_len, {recv}->{fname});"],
                    f"void {cname}(int64_t h, double *out, size_t out_len)",
                    f"export function get{st.name}{fname[0].upper()}{fname[1:]}"
                    f"(v: {st.name}): {sub.name} {{ raw.get{st.name}"
                    f"{fname[0].upper()}{fname[1:]}(v.handle, RW); "
                    f"return T.read{sub.name}(RW); }}"))
            elif not star and count == 1 and sub is not None:
                out[module].append(Field(
                    st.name, fname, "borrow", base,
                    f"get{st.name}{fname[0].upper()}{fname[1:]}", ["Num"], "Num",
                    "i64", ["i64"],
                    [f"    return (int64_t)(intptr_t)&{recv}->{fname};"],
                    f"int64_t {cname}(int64_t h)",
                    f"export function get{st.name}{fname[0].upper()}{fname[1:]}"
                    f"(v: {st.name}): {sub.name} {{ return new {sub.name}(raw.get{st.name}"
                    f"{fname[0].upper()}{fname[1:]}(v.handle)); }}"))
            elif star and sub is not None and (st.name, fname) in COUNTED:
                member = f"get{st.name}{fname[0].upper()}{fname[1:]}At"
                at = f"{cname}_at"
                if sub.kind == "value":
                    out[module].append(Field(
                        st.name, fname, "win_at", base, member,
                        ["Num", "Num", "(Prim<F64>)"], "Void", "void",
                        ["i64", "i64", "ptr"],
                        [f"    tsi_gfx_write_{snake(sub.name)}(out, out_len, {recv}->{fname}[i]);"],
                        f"void {at}(int64_t h, int64_t i, double *out, size_t out_len)",
                        f"export function {member}(v: {st.name}, i: number): "
                        f"{sub.name} {{ raw.{member}(v.handle, i, RW); "
                        f"return T.read{sub.name}(RW); }}"))
                else:
                    out[module].append(Field(
                        st.name, fname, "borrow_at", base, member,
                        ["Num", "Num"], "Num", "i64", ["i64", "i64"],
                        [f"    return (int64_t)(intptr_t)&{recv}->{fname}[i];"],
                        f"int64_t {at}(int64_t h, int64_t i)",
                        f"export function {member}(v: {st.name}, i: number): "
                        f"{sub.name} {{ return new {sub.name}(raw.{member}"
                        f"(v.handle, i)); }}"))
            elif star and base in ("int", "unsigned int") and (st.name, fname) in COUNTED:
                member = f"get{st.name}{fname[0].upper()}{fname[1:]}At"
                out[module].append(Field(
                    st.name, fname, "num_at", base, member,
                    ["Num", "Num"], "Num", "i64", ["i64", "i64"],
                    [f"    return (int64_t){recv}->{fname}[i];"],
                    f"int64_t {cname}_at(int64_t h, int64_t i)",
                    f"export function {member}(v: {st.name}, i: number): number "
                    f"{{ return raw.{member}(v.handle, i); }}"))
    return out


# ------------------------------------------------------------------ writing

def c_signature(fn):
    ps = ", ".join(fn.c_params) or "void"
    return f"{fn.c_ret}{'' if fn.c_ret.endswith('*') else ' '}{fn.cname}({ps})"


def emit_c(module, structs, used, built, fields, first):
    out = [
        f"// `ferrits:raylib/{module}`, one wrapper per raylib entry point in it.",
        "//",
        "// Written by `runtime/vendor/raylib/genshim.py` from `raylib.h`, which is",
        "// the only place to change any of it: the same parse writes the member",
        "// table, the runtime table and the TypeScript over them, so the four cannot",
        "// disagree about arity. `runtime/gfx.c` beside this is the hand-written",
        "// half, and `runtime/gfx.h` carries what they share.",
        "//",
        "// The marshalling is described at the top of the generator. In short: a",
        "// value struct arrives flattened or through a `Float64Array` window and",
        "// leaves through one, a `Color` is one `i64` as 0xRRGGBBAA, and anything",
        "// holding a pointer of its own is malloc\'d once and travels as an `i64`.",
        '#include "gfx.h"',
        "",
    ]
    if module == "gui":
        out.insert(-1, '#include "raygui.h"')
    if first:
        out += [
            "// The window each value struct travels through, read and written field by",
            "// field rather than memcpy\'d: the window is `double` and the struct is a",
            "// mix of `float` and `int`, so the conversion is the point of it.",
            "",
        ]
        for st in windowed_structs(structs, used):
            n = snake(st.name)
            if st.name == "Color":
                out += [
                    "Color tsi_gfx_read_color(const double *w, size_t w_len) {",
                    "    return tsi_gfx_color((int64_t)*tsi_gfx_window(w, w_len, 1));",
                    "}",
                    "",
                    "void tsi_gfx_write_color(double *w, size_t w_len, Color v) {",
                    "    *tsi_gfx_window_mut(w, w_len, 1) = (double)tsi_gfx_color_out(v);",
                    "}",
                    "",
                ]
                continue
            out.append(f"{st.name} tsi_gfx_read_{n}(const double *w, size_t w_len) {{")
            out.append(f"    const double *d = tsi_gfx_window(w, w_len, {len(st.leaves)});")
            out.append(f"    {st.name} v;")
            for i, (path, cty) in enumerate(st.leaves):
                out.append(f"    v.{path} = tsi_gfx_color((int64_t)d[{i}]);"
                           if cty == "Color" else
                           f"    v.{path} = ({cty})d[{i}];")
            out.append("    return v;")
            out.append("}")
            out.append("")
            out.append(f"void tsi_gfx_write_{n}(double *w, size_t w_len, {st.name} v) {{")
            out.append(f"    double *d = tsi_gfx_window_mut(w, w_len, {len(st.leaves)});")
            for i, (path, cty) in enumerate(st.leaves):
                out.append(f"    d[{i}] = (double)tsi_gfx_color_out(v.{path});"
                           if cty == "Color" else
                           f"    d[{i}] = (double)v.{path};")
            out.append("}")
            out.append("")
    for fn in built:
        out.append(c_signature(fn) + " {")
        out.extend(fn.pre)
        out.extend(fn.body)
        out.extend(fn.post)
        out.append("}")
        out.append("")
    if fields:
        out.append("// The fields of the structs raylib keeps behind a handle. A pointer one")
        out.append("// answers is borrowed: it points into what the outer handle owns.")
        out.append("")
    for f in fields:
        out.append(f.c_sig + " {")
        out.extend(f.c_lines)
        out.append("}")
        out.append("")
    return "\n".join(out)


def windowed_structs(structs, used):
    return sorted((s for s in structs.values()
                   if s.kind == "value" and s.name in used),
                  key=lambda s: s.name)


def emit_gfx_h(structs, used):
    out = [
        "// Shared declarations for `@ferrits/raylib` C shims over `<ferrits.h>`.",
        "#ifndef TS_GFX_H",
        "#define TS_GFX_H",
        "",
        "#include <ferrits.h>",
        '#include "raylib.h"',
        "",
        "#if !defined(GRAPHICS_API_OPENGL_33) && !defined(GRAPHICS_API_OPENGL_ES3)",
        "#define GRAPHICS_API_OPENGL_33 1",
        "#endif",
        '#include "rlgl.h"',
        "",
        "#include <stdbool.h>",
        "#include <stddef.h>",
        "#include <stdint.h>",
        "",
        "Color tsi_gfx_color(int64_t rgba);",
        "int64_t tsi_gfx_color_out(Color c);",
        "int64_t tsi_gfx_box(const void *v, size_t n);",
        "void tsi_gfx_unbox(int64_t h);",
        "const double *tsi_gfx_window(const double *w, size_t len, size_t n);",
        "double *tsi_gfx_window_mut(double *w, size_t len, size_t n);",
        "ferrits_str tsi_gfx_str(const char *s);",
        "ferrits_str tsi_gfx_str_owned(char *s);",
        "FERRITS_NORETURN void tsi_gfx_fail(const char *what);",
        "",
    ]
    for st in windowed_structs(structs, used):
        n = snake(st.name)
        out.append(f"{st.name} tsi_gfx_read_{n}(const double *w, size_t w_len);")
        out.append(f"void tsi_gfx_write_{n}(double *w, size_t w_len, {st.name} v);")
    out += ["", "#endif", ""]
    return "\n".join(out)


def api_to_native_param(api, rt):
    a = api.strip("()")
    if a == "Num":
        return "f64" if rt == "double" else ("i32" if rt == "i32" else "i53")
    if a == "Bool":
        return "bool"
    if a == "Str":
        return "cstr"
    if a == "[Str]":
        return "ts_str_array"
    if a == "[Num]":
        return "ts_num_array"
    if a in SLICE_C:
        return SLICE_C[a][1]
    raise RuntimeError(f"unmapped native param {api!r} / {rt!r}")


def api_to_native_ret(api, rt):
    a = api.strip("()")
    if a == "Void":
        return "void"
    if a == "Num":
        return "f64" if rt == "double" else ("i32" if rt == "i32" else "i53")
    if a == "Bool":
        return "bool"
    if a == "Str":
        return "ts_str"
    if a == "Bytes":
        return "ts_u8_array"
    if a == "Prim<F32>":
        return "ts_f32_array"
    if a == "Prim<I32>":
        return "ts_i32_array"
    if a == "Prim<U32>":
        return "ts_u32_array"
    if a == "Prim<F64>":
        return "ts_f64_array"
    if a == "[Str]":
        return "ts_str_array"
    if a == "[Num]":
        return "ts_num_array"
    raise RuntimeError(f"unmapped native ret {api!r} / {rt!r}")


def native_param_to_c(nty, name):
    m = {
        "i53": [f"int64_t {name}"],
        "i32": [f"int32_t {name}"],
        "f64": [f"double {name}"],
        "bool": [f"bool {name}"],
        "cstr": [f"const char *{name}"],
        "ts_str_array": [f"ferrits_str_array {name}"],
        "ts_num_array": [f"ferrits_num_array {name}"],
        "u8_slice": [f"const uint8_t *{name}", f"size_t {name}_len"],
        "f32_slice": [f"const float *{name}", f"size_t {name}_len"],
        "f64_slice": [f"double *{name}", f"size_t {name}_len"],
        "i32_slice": [f"int32_t *{name}", f"size_t {name}_len"],
        "u32_slice": [f"uint32_t *{name}", f"size_t {name}_len"],
        "i16_slice": [f"int16_t *{name}", f"size_t {name}_len"],
        "u16_slice": [f"const uint16_t *{name}", f"size_t {name}_len"],
    }
    return m[nty]


def native_ret_to_c(nty):
    return {
        "void": "void",
        "i53": "int64_t",
        "i32": "int32_t",
        "f64": "double",
        "bool": "bool",
        "ts_str": "ferrits_str",
        "ts_u8_array": "ferrits_u8_array",
        "ts_i32_array": "ferrits_i32_array",
        "ts_u32_array": "ferrits_u32_array",
        "ts_f32_array": "ferrits_f32_array",
        "ts_f64_array": "ferrits_f64_array",
        "ts_str_array": "ferrits_str_array",
        "ts_num_array": "ferrits_num_array",
    }[nty]


def emit_native_dts(module, built, hand, extra, refused, fields):
    used_types = {"Symbol"}
    rows = []

    def wrap_ret(cname, ret_ty, throws):
        used_types.add(ret_ty)
        inner = f"Throws<{ret_ty}>" if throws else ret_ty
        if throws:
            used_types.add("Throws")
        return f'Symbol<"{cname}", {inner}>'

    for fn in built:
        ps = []
        for pname, nty in fn.native_params:
            used_types.add(nty)
            ps.append(f"{pname}: {nty}")
        ret = wrap_ret(fn.cname, fn.native_ret, fn.throws)
        rows.append((camel(fn.name), f"export declare function {camel(fn.name)}({', '.join(ps)}): {ret};"))

    for cname, h in hand:
        ps = []
        for i, api in enumerate(h.api):
            nty = api_to_native_param(api, h.rt_params[i])
            used_types.add(nty)
            ps.append(f"a{i}: {nty}")
        rty = api_to_native_ret(h.ret, h.rt_ret)
        ret = wrap_ret(f"ts_gfx_{snake(cname)}", rty, True)
        rows.append((h.member, f"export declare function {h.member}({', '.join(ps)}): {ret};"))

    for e in extra:
        ps = []
        for i, api in enumerate(e.api):
            nty = api_to_native_param(api, e.rt_params[i])
            used_types.add(nty)
            ps.append(f"a{i}: {nty}")
        rty = api_to_native_ret(e.ret, e.rt_ret)
        throws = e.throws or any("Prim<F64>" in p for p in e.api)
        ret = wrap_ret(e.cname, rty, throws)
        rows.append((e.member, f"export declare function {e.member}({', '.join(ps)}): {ret};"))

    for f in fields:
        ps = []
        for i, api in enumerate(f.api):
            nty = api_to_native_param(api, f.rt_params[i])
            used_types.add(nty)
            ps.append(f"a{i}: {nty}")
        rty = api_to_native_ret(f.ret, f.rt_ret)
        cname = f.c_sig.split("(")[0].split()[-1].lstrip("*")
        throws = f.kind in ("win", "winset", "win_at")
        ret = wrap_ret(cname, rty, throws)
        rows.append((f.member, f"export declare function {f.member}({', '.join(ps)}): {ret};"))

    for name, why in refused:
        used_types.add("Refused")
        esc = why.replace("\\", "\\\\").replace('"', '\\"')
        rows.append((camel(name), f'export declare function {camel(name)}(): Refused<"{esc}">;'))

    used_types.discard("void")
    imports = ", ".join(sorted(used_types))
    head = [
        f"// Native C bindings for `@ferrits/raylib` ({module} module).",
        "// Generated by `vendor/raylib/genshim.py` — do not edit by hand.",
        f'import type {{ {imports} }} from "ferrits:native";',
        "",
    ]
    rows.sort(key=lambda r: r[0])
    return "\n".join(head + [r[1] for r in rows]) + "\n"


def emit_gfx_abi_h(built_all, fields_all):
    out = [
        "// Compile-time ABI verification header for `@ferrits/raylib`.",
        "// Generated by `vendor/raylib/genshim.py`.",
        "#ifndef TS_GFX_ABI_H",
        "#define TS_GFX_ABI_H",
        '#include "gfx.h"',
        "",
    ]
    decls = []
    for m in MODULES:
        for fn in built_all[m]:
            decls.append(c_signature(fn) + ";")
        for f in fields_all[m]:
            decls.append(f.c_sig + ";")
    for cname, h in sorted(HAND.items()):
        cparams = []
        for i, api in enumerate(h.api):
            nty = api_to_native_param(api, h.rt_params[i])
            cparams.extend(native_param_to_c(nty, f"a{i}"))
        cret = native_ret_to_c(api_to_native_ret(h.ret, h.rt_ret))
        ps = ", ".join(cparams) or "void"
        decls.append(f"{cret} ts_gfx_{snake(cname)}({ps});")
    for e in EXTRA:
        cparams = []
        for i, api in enumerate(e.api):
            nty = api_to_native_param(api, e.rt_params[i])
            cparams.extend(native_param_to_c(nty, f"a{i}"))
        cret = native_ret_to_c(api_to_native_ret(e.ret, e.rt_ret))
        ps = ", ".join(cparams) or "void"
        decls.append(f"{cret} {e.cname}({ps});")
    out.extend(sorted(set(decls)))
    out += ["", "#endif", ""]
    return "\n".join(out)


RT_HEAD = """//! `ferrits:raylib/{module}`, over raylib\'s {module} module.
//!
//! Generated by `runtime/vendor/raylib/genshim.py`; edit that, not this. The
//! same parse writes `crates/ferrits/src/api/raylib/{module}.rs` and `runtime/gfx_{module}.c`,
//! which is what keeps a member\'s arity and its helper\'s arity one number.
//!
//! `NONE` marks the ones that can throw, which is every loader: a texture that
//! did not load is a failure a program can act on, and the alternative is a
//! zero id that draws nothing three calls later. A draw call cannot throw and
//! says so, because a landing pad per sprite per frame is not what a frame has
//! to spend.
//!
//! None of them is `LOOP`. raylib leaves no work behind for the event loop to
//! come back to; the frame loop is `lib/@ferrits/raylib/loop.ts` over `setTimeout`, so what
//! drives a frame is the loop the program already had.

use super::super::{{Flag, Rt, rt}};

pub(crate) static MEMBERS: &[Rt] = &[
"""


def emit_rt(module, built, hand, extra, fields):
    rows = []
    for fn in built:
        flag = "Flag::NONE" if fn.throws else "Flag::NOUNWIND"
        ps = ", ".join(f'"{p}"' for p in fn.rt_params)
        rows.append(f'    rt("{fn.cname}", "{fn.rt_ret}", &[{ps}], {flag}),')
    for cname, h in hand:
        ps = ", ".join(f'"{p}"' for p in h.rt_params)
        rows.append(f'    rt("ts_gfx_{snake(cname)}", "{h.rt_ret}", &[{ps}], Flag::NONE),')
    for cname, ret, params, throws in extra:
        ps = ", ".join(f'"{p}"' for p in params)
        flag = "Flag::NONE" if throws else "Flag::NOUNWIND"
        rows.append(f'    rt("{cname}", "{ret}", &[{ps}], {flag}),')
    for f in fields:
        ps = ", ".join(f'"{p}"' for p in f.rt_params)
        name = f.c_sig.split("(")[0].split()[-1].lstrip("*")
        rows.append(f'    rt("{name}", "{f.rt_ret}", &[{ps}], Flag::NOUNWIND),')
    rows.sort()
    return RT_HEAD.format(module=module) + "\n".join(rows) + "\n];\n"


API_HEAD = """//! `ferrits:raylib/{module}`: raylib\'s {module} module, whole.
//!
//! Generated by `runtime/vendor/raylib/genshim.py` from `raylib.h`; edit the
//! generator, never this. The same parse writes `crates/ferrits/src/rt/raylib/{module}.rs` and
//! `runtime/gfx_{module}.c`, so a member, its helper and the wrapper behind it
//! agree about arity by construction rather than by review.
//!
//! **This is not node\'s surface**, so nothing here is checked against node and
//! `conformance.sh` cannot see it. `benchmarks/raylib/golden.sh` is what stands
//! in: it renders to a `RenderTexture` with no window on the screen and hashes
//! the pixels, which is the only gate a binding to a GPU can have.
//!
//! This is the table, and it takes what a table can spell: doubles, packed
//! colours, `Float64Array` windows and `i64` handles. What a program is meant
//! to write against is `ferrits:raylib`, the TypeScript over it in `lib/@ferrits/raylib/`,
//! where a `Vector2` is a class and a `Color` is a class and neither allocates.

use super::super::*;

members! {{
    "ferrits:raylib/raw/{module}" {{
"""


def emit_api(module, built, hand, extra, refused, fields):
    rows = []
    for fn in built:
        args = [f"At({i})" for i in range(len(fn.api_params))]
        rows.append(
            f"        fn {fn.member}({', '.join(tt(p) for p in fn.api_params)})"
            f" -> {tt(fn.api_ret)} =\n"
            f'            Lower::Rt("{fn.cname}", &[{", ".join(args)}]);')
    for cname, h in hand:
        args = ", ".join([f"At({i})" for i in range(len(h.api))]
                         + (["Ops"] if h.doc == "Ops" else []))
        rows.append(
            f"        fn {h.member}({', '.join(tt(p) for p in h.api)})"
            f" -> {tt(h.ret)} =\n"
            f'            Lower::Rt("ts_gfx_{snake(cname)}", &[{args}]);')
    for e in extra:
        args = ", ".join(f"At({i})" for i in range(len(e.api)))
        rows.append(
            "\n".join(f"        // {l}" for l in wrap(e.doc, 70)) + "\n"
            f"        fn {e.member}({', '.join(tt(p) for p in e.api)})"
            f" -> {tt(e.ret)} =\n"
            f'            Lower::Rt("{e.cname}", &[{args}]);')
    for _m, member, params, ret, cname, doc in (
            e for e in EXTRA_API if e[0] == module):
        args = ", ".join(f"At({i})" for i in range(len(params)))
        rows.append(
            "\n".join(f"        // {l}" for l in wrap(doc, 70)) + "\n"
            f"        fn {member}({', '.join(tt(p) for p in params)})"
            f" -> {tt(ret)} =\n"
            f'            Lower::Rt("{cname}", &[{args}]);')
    for f in fields:
        args = [f"At({i})" for i in range(len(f.api))]
        name = f.c_sig.split("(")[0].split()[-1].lstrip("*")
        rows.append(
            f"        fn {rust_name(f.member)}({', '.join(tt(p) for p in f.api)})"
            f" -> {tt(f.ret)} =\n"
            f'            Lower::Rt("{name}", &[{", ".join(args)}]);')
    for name, why in refused:
        rows.append(
            "\n".join(f"        // {l}" for l in wrap(why, 70)) + "\n"
            f"        fn {rust_name(camel(name))}() -> Void = Lower::Todo;")
    return API_HEAD.format(module=module) + "\n\n".join(sorted(rows)) + "\n    }\n}\n"


def tt(ty):
    """One token tree, which is what `members!` takes per parameter.

    `Prim<F32>` is three tokens and the macro matches a `tt`, so a type spelled
    with angle brackets is parenthesised. The macro has an arm for exactly
    this."""
    return f"({ty})" if "<" in ty else ty


def wrap(text, width):
    words, line, out = text.split(), "", []
    for w in words:
        if line and len(line) + 1 + len(w) > width:
            out.append(line)
            line = w
        else:
            line = (line + " " + w).strip()
    if line:
        out.append(line)
    return out


# ------------------------------------------------------------- TypeScript

def ts_default(cty):
    return "false" if cty == "bool" else "0"


def ts_read(path):
    """A leaf path as TypeScript reads it.

    An indexed step is `T | undefined` here, so every `]` that something
    follows takes a `!`, and so does a trailing one. `v.projection[0].m0`
    becomes `v.projection[0]!.m0`."""
    return path.replace("].", "]!.") + ("!" if path.endswith("]") else "")


def ts_write(path):
    """The same path as an assignment target, where a trailing index needs no
    `!`: `v.params[0] = x` is a store and not a read."""
    return path.replace("].", "]!.")


def ts_pack(path, cty):
    """One field on its way into a window, which is doubles all the way."""
    read = "v." + ts_read(path)
    if cty == "Color":
        return read + ".rgba"
    if cty == "bool":
        return read + " ? 1 : 0"
    return read


def ts_unpack(i, cty):
    if cty == "Color":
        return f"Color.of(w[{i}]!)"
    if cty == "bool":
        return f"w[{i}]! !== 0"
    return f"w[{i}]!"


def emit_types(structs):
    """The structs raylib carries, as classes, and the packing either side."""
    out = [
        "// The structs raylib carries, as classes.",
        "//",
        "// Generated by `runtime/vendor/raylib/genshim.py`; edit that, not this. The",
        "// math types are not here: `Vector2`, `Vector3`, `Vector4`, `Matrix`,",
        "// `Color` and `Rectangle` are written by hand in `@ferrits/math`, because",
        "// chaining is what makes them worth having and a generator has nothing to",
        "// say about `a.add(b).scale(0.5)`.",
        "//",
        "// A class holding a `handle` is a pointer into memory raylib owns. Its",
        "// `unload` is raylib's own `Unload*`; there is no collector behind it,",
        "// exactly as there is none behind raylib in C.",
        "",
        "import { Matrix, Rectangle, Vector2, Vector3, Vector4 } from \"@ferrits/math/linear\";",
        "import { Color } from \"@ferrits/math/colors\";",
        "",
    ]
    # The handle classes.
    for st in sorted((s for s in structs.values() if s.kind == "handle"),
                     key=lambda s: s.name):
        out += [
            f"export class {st.name} {{",
            "  handle: number;",
            "  constructor(handle: number) { this.handle = handle; }",
            f"  static of(handle: number): {st.name} {{ return new {st.name}(handle); }}",
            "}",
            "",
        ]
    # The value classes that are not hand-written.
    for st in sorted((s for s in structs.values()
                      if s.kind == "value" and s.name not in HAND_TS),
                     key=lambda s: s.name):
        fields, ctor, assign = [], [], []
        for ctype, fname, count in st.fields:
            base = ALIAS.get(ctype, ctype)
            if count > 1:
                if base in structs:
                    ty = f"{base}[]"
                    mk = "[" + ", ".join([f"new {base}()"] * count) + "]"
                else:
                    ty = "boolean[]" if base == "bool" else "number[]"
                    zero = "false" if base == "bool" else "0"
                    mk = "[" + ", ".join([zero] * count) + "]"
            elif base in structs:
                ty, mk = base, f"new {base}()"
            elif base == "bool":
                ty, mk = "boolean", "false"
            else:
                ty, mk = "number", "0"
            fields.append(f"  {fname}: {ty};")
            ctor.append(f"{fname}: {ty} = {mk}")
            assign.append(f"    this.{fname} = {fname};")
        out += [f"export class {st.name} {{"] + fields + [
            "  constructor(" + ", ".join(ctor) + ") {",
            *assign,
            "  }",
            "}",
            "",
        ]
    # The packing, for the ones that travel through a window.
    for st in sorted((s for s in structs.values() if s.kind == "value"),
                     key=lambda s: s.name):
        if st.name == "Color":
            out += [
                "export function packColor(v: Color, w: Float64Array): void "
                "{ w[0] = v.rgba; }",
                "",
                "export function unpackColor(v: Color, w: Float64Array): void "
                "{ v.rgba = w[0]!; }",
                "",
                "export function readColor(w: Float64Array): Color "
                "{ return Color.of(w[0]!); }",
                "",
            ]
            continue
        n = len(st.leaves)
        paths = [p for p, _ in st.leaves]
        _ = paths
        out += [
            f"export function pack{st.name}(v: {st.name}, w: Float64Array): void {{",
            *[f"  w[{i}] = {ts_pack(p, c)};" for i, (p, c) in enumerate(st.leaves)],
            "}",
            "",
            f"export function unpack{st.name}(v: {st.name}, w: Float64Array): void {{",
            *[f"  v.{ts_write(p)} = {ts_unpack(i, c)};"
              for i, (p, c) in enumerate(st.leaves)],
            "}",
            "",
            f"export function read{st.name}(w: Float64Array): {st.name} {{",
            f"  const v = new {st.name}();",
            f"  unpack{st.name}(v, w);",
            "  return v;",
            "}",
            "",
        ]
        _ = n
    return "\n".join(out)


TS_IMPORT = {
    "core": "raw", "shapes": "raw", "textures": "raw",
    "text": "raw", "models": "raw", "audio": "raw",
}

TS_HEAD = """// raylib\'s {module} module, in TypeScript.
//
// Generated by `vendor/raylib/genshim.py`; edit that, not this.

import * as raw from "./native_{module}";
import * as T from "./types";
"""


def emit_ts(module, structs, built, hand, extra, fields, max_windows):
    out = [TS_HEAD.format(module=module)]
    seen = ({t for fn in built for _n, t in fn.ts_params} |
            {fn.ts_ret for fn in built} |
            {getattr(fn, "ts_out").name for fn in built
             if getattr(fn, "ts_out", None) is not None})
    for _c, h in hand:
        seen |= {n for n in structs if re.search(rf"\b{n}\b", h.ts)}
    for f in fields:
        seen |= {n for n in structs if re.search(rf"\b{n}\b", f.ts)}
    maths = sorted(n for n in seen if n in HAND_TS)
    used = sorted(n for n in seen if n in structs and n not in HAND_TS)
    linear = [name for name in maths if name != "Color"]
    if linear:
        out.append("import { " + ", ".join(linear) + " } from \"@ferrits/math/linear\";")
    if "Color" in maths:
        out.append("import { Color } from \"@ferrits/math/colors\";")
    if used:
        out.append("import { " + ", ".join(used) + " } from \"./types\";")
    if maths or used:
        out.append("")
    for i in range(max(max_windows, 0)):
        out.append(f"const W{i} = new Float64Array(80);")
    if (any(getattr(fn, "ts_out", None) is not None for fn in built)
            or any(f.kind in ("win", "win_at") for f in fields)):
        out.append("const RW = new Float64Array(80);")
    out.append("")

    for fn in built:
        ps = ", ".join(f"{n}: {t}" for n, t in fn.ts_params)
        args = list(fn.ts_args)
        lines = [f"export function {camel(fn.name)}({ps}): {fn.ts_ret} {{"]
        lines += fn.ts_pre
        out_st = getattr(fn, "ts_out", None)
        if out_st is not None:
            args.append("RW")
            lines.append(f"  raw.{camel(fn.name)}({', '.join(args)});")
            lines += fn.ts_post
            lines.append(f"  return T.read{out_st.name}(RW);")
        elif fn.ts_ret == "void":
            lines.append(f"  raw.{camel(fn.name)}({', '.join(args)});")
            lines += fn.ts_post
        else:
            expr = fn.ts_ret_expr % f"raw.{camel(fn.name)}({', '.join(args)})"
            if fn.ts_post:
                lines.append(f"  const r = {expr};")
                lines += fn.ts_post
                lines.append("  return r;")
            else:
                lines.append(f"  return {expr};")
        lines.append("}")
        lines.append("")
        out += lines

    for _cname, h in hand:
        out.append(h.ts)
        out.append("")
    api_ts = {"Void": "void", "Bool": "boolean", "Num": "number", "Str": "string",
              "Promise<Void>": "Promise<void>"}
    for e in extra:
        if e.ts is not None:
            out.append(e.ts)
            out.append("")
            continue
        ps = ", ".join(f"a{i}: {api_ts[p]}" for i, p in enumerate(e.api))
        call = ", ".join(f"a{i}" for i in range(len(e.api)))
        rt = api_ts[e.ret]
        out.append(f"export function {e.member}({ps}): {rt} "
                   f"{{ {'' if rt == 'void' else 'return '}raw.{e.member}({call}); }}")
        out.append("")
    if module == "core":
        out.append('import { pumpLoop as _pumpLoop, frameGap as _frameGap } from "ferrits:loop";')
        out.append("export function pumpLoop(ms: number): void { _pumpLoop(ms); }")
        out.append("export function frameGap(ms: number): Promise<void> { return _frameGap(ms); }")
        out.append("")
    for f in fields:
        out.append(f.ts)
        out.append("")
    return "\n".join(out)


def ts_ty(t):
    if t in ("number", "boolean", "string", "void", "Float32Array", "Float64Array",
             "Uint8Array", "Int32Array", "Uint32Array", "Int16Array", "Uint16Array"):
        return t
    return t


def emit_consts(sources):
    """raylib's, rlgl's and raygui's enumerations, as const objects a program
    can spell. rlgl's were left out once, and `rlGetVersion()` answered a
    number nothing could name."""
    out = [
        "// raylib's, rlgl's and raygui's enumerations.",
        "//",
        "// Generated by `runtime/vendor/raylib/genshim.py`; edit that, not this.",
        "// A `const` object rather than a TypeScript `enum`, which is a runtime",
        "// object nothing here needs: these are numbers the table takes, and the",
        "// names are raylib's own so its documentation reads across.",
        "",
    ]
    body = "\n".join(strip_comments(s) for s in sources)
    for m in re.finditer(r"typedef enum\s*\{(.*?)\}\s*(\w+)\s*;", body, re.S):
        inner, name = m.group(1), m.group(2)
        out.append(f"export const {name} = {{")
        value = -1
        for part in inner.split(","):
            part = " ".join(part.split())
            if not part:
                continue
            if "=" in part:
                k, v = part.split("=", 1)
                k, v = k.strip(), v.strip()
                try:
                    value = int(v, 0)
                except ValueError:
                    # `A = B | C` and the like: resolved by the C compiler, and
                    # spelled here as the expression over the names already out.
                    out.append(f"  {k}: {resolve(v)},")
                    continue
            else:
                k = part
                value += 1
            out.append(f"  {k}: {value},")
        out.append("} as const;")
        out.append("")
    return "\n".join(out)


def resolve(expr):
    return expr


# --------------------------------------------------------------------- main

def main():
    src = open(HEADER, encoding="utf-8", errors="replace").read()
    sources = {h: open(h, encoding="utf-8", errors="replace").read()
               for h, _f, _m in HEADERS}
    # One struct table across every header, because rlgl and raygui both take
    # raylib's: `GuiButton(Rectangle, const char *)` is the same `Rectangle`.
    structs = {}
    for text in sources.values():
        structs.update(parse_structs(strip_comments(text)))
    classify(structs)
    decls = []
    for h, fixed, marker in HEADERS:
        decls += parse_decls(sources[h], fixed, marker)

    built = {m: [] for m in MODULES}
    refused = {m: [] for m in MODULES}
    windows = {m: 0 for m in MODULES}
    total = 0
    for module, ret, rstar, const_ret, name, params, bad in decls:
        if name in DENY:
            refused[module].append((name, DENY[name]))
            continue
        if name in HAND:
            continue
        try:
            if bad:
                raise Refuse("variadic")
            fn = Fn(module, ret, rstar, const_ret, name, params, structs)
            built[module].append(fn)
            windows[module] = max(windows[module], fn.windows)
            total += 1
        except Refuse as e:
            refused[module].append((name, f"not yet bound: {e}"))

    fields = accessors(structs)
    used = set()
    for m in MODULES:
        for fn in built[m]:
            used |= fn.windowed_names
        for f in fields[m]:
            if f.kind in ("win", "win_at"):
                used.add(ALIAS.get(f.ctype, f.ctype))
    write("c/gfx.h", emit_gfx_h(structs, used))
    write("c/gfx_abi.h", emit_gfx_abi_h(built, fields))
    write("raw/types.ts", emit_types(structs))
    write("raw/consts.ts", emit_consts([sources[h] for h, _f, _m in HEADERS]))
    for i, m in enumerate(MODULES):
        hand = sorted(((c, h) for c, h in HAND.items() if h.module == m),
                      key=lambda p: p[0])
        extra = [e for e in EXTRA if e.module == m]
        write(f"c/gfx_{m}.c",
              emit_c(m, structs, used, built[m], fields[m], i == 0))
        write(f"raw/native_{m}.d.ts",
              emit_native_dts(m, built[m], hand, extra, refused[m], fields[m]))
        write(f"raw/{m}.ts",
              emit_ts(m, structs, built[m], hand, extra, fields[m], windows[m]))
    write("all.ts", emit_all(built, fields))

    for m in MODULES:
        names = [fn.member for fn in built[m]]
        names += [h.member for c, h in HAND.items() if h.module == m]
        names += [f.member for f in fields[m]]
        dup = sorted({n for n in names if names.count(n) > 1})
        if dup:
            sys.exit(f"ferrits:raylib/{m} declares these twice: {', '.join(dup)}")

    left = sum(len(v) for v in refused.values())
    acc = sum(len(v) for v in fields.values())
    print(f"raylib {version(src)}: {len(decls)} entry points, {total} generated, "
          f"{len(HAND)} by hand, {left} declared and not built; "
          f"{len(EXTRA)} members with no entry point behind them and "
          f"{acc} struct field accessors beside them")
    if "-v" in sys.argv:
        for m in MODULES:
            for n, w in refused[m]:
                print(f"    {m:9s} {n:28s} {w}")
    return structs, built, refused


ALL_HEAD = """// Every generated entry point, re-exported by name.
//
// `ferrits:raylib` is the ergonomic layer -- `texture.draw(at)`, `window.width`,
// `gui.checkBox(r, "On", on)` -- and this is what makes it complete rather than
// a selection: every one of raylib\'s, rlgl\'s and raygui\'s functions is here
// under its own name, so anything the shaped layer has no opinion about is
// still one import away.
//
// Functions only. The two layers both have a `Texture` and a `Font` and mean
// different things by them -- one is raylib\'s five-field struct, the other the
// class with `draw` on it -- so the type names stay where they were declared
// and `ferrits:raylib/raylib` is where the raw ones are exported from.
//
// Generated by `runtime/vendor/raylib/genshim.py`; edit that, not this.

"""


def emit_all(built, fields):
    out = [ALL_HEAD]
    for m in MODULES:
        names = sorted({camel(fn.name) for fn in built[m]}
                       | {h.member for c, h in HAND.items() if h.module == m}
                       | {e.member for e in EXTRA if e.module == m}
                       | {e[1] for e in EXTRA_API if e[0] == m}
                       | {f.member for f in fields[m]})
        out.append(f"export {{")
        for n in names:
            out.append(f"  {n},")
        out.append(f'}} from "./raw/{m}";')
        out.append("")
    return "\n".join(out)


MOD_HEAD = {
    "rt": """//! The runtime\'s side of `ferrits:raylib`, one file per capability.
//!
//! Six files rather than one, matching the six surfaces a program imports and
//! the six units in `runtime/`. Every one of them is generated by
//! `runtime/vendor/raylib/genshim.py`; this is the only hand-written line.
""",
    "api": """//! `ferrits:raylib`: raylib, bound whole.
//!
//! Six surfaces split by what a program is doing rather than by raylib\'s own
//! file layout, one file each, all generated by
//! `runtime/vendor/raylib/genshim.py` from `raylib.h`.
//!
//! What a program imports is `ferrits:raylib`, which is TypeScript in `lib/@ferrits/raylib/`
//! compiled with the program: this is the boundary underneath it.
""",
}


def emit_mod(which):
    vis = "pub(super)" if which == "rt" else "pub"
    out = [MOD_HEAD[which], ""]
    for m in MODULES:
        out.append(f"pub mod {m};")
    out.append("")
    _ = vis
    return "\n".join(out) + "\n"


def write(rel, text):
    path = os.path.join(PKG_ROOT, rel)
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "w", encoding="utf-8") as f:
        f.write(text)


def version(src):
    m = re.search(r'#define RAYLIB_VERSION\s+"([^"]+)"', src)
    return m.group(1) if m else "?"


if __name__ == "__main__":
    main()
