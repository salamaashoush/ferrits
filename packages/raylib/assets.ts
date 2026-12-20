// Textures, images, fonts, shaders and render targets, as things that know
// how to draw themselves.
//
// raylib is `DrawTexturePro(texture, source, dest, origin, rotation, tint)`
// with six arguments in an order nobody remembers. Here it is
// `texture.draw(at)` for the common case and an options bag for the rest, and
// the texture is the receiver because it is the noun the sentence is about.
//
// Every one of these owns memory raylib allocated and has an `unload`. There
// is no collector behind them, exactly as there is none behind raylib in C:
// what a program loads it unloads, and a `Texture` that outlives its window is
// the same mistake here as there.

import * as tex from "./raw/textures";
import * as txt from "./raw/text";
import * as core from "./raw/core";
import * as gl from "./raw/gl";
import * as mdl from "./raw/models";
import * as T from "./raw/types";
import { Matrix, Rectangle, Vector2 } from "@ferrits/math/linear";
import { Color, WHITE } from "@ferrits/math/colors";
import { rlGlVersion } from "./raw/consts";

export interface DrawTextureOptions {
  /// Multiplied into every pixel. `WHITE` leaves it alone, and a colour with
  /// alpha below 255 is how a sprite fades out.
  tint?: Color;
  /// Degrees, clockwise, about `origin`.
  rotation?: number;
  scale?: number;
  /// The point the sprite is positioned and rotated about, in pixels from its
  /// top left. Half its size is what a sprite that turns about its middle
  /// wants; `Texture.centre` is that.
  origin?: Vector2;
  /// The part of the texture to take, which is what an atlas is read with. A
  /// negative width flips it, which is how a character faces left.
  source?: Rectangle;
}

export class Texture {
  /// The struct raylib holds: `id`, `width`, `height`, `mipmaps`, `format`.
  /// Reachable so that anything this class does not wrap can still be reached
  /// through `ferrits:raylib/raylib`.
  readonly raw: T.Texture;

  constructor(raw: T.Texture) { this.raw = raw; }

  /// From a file. PNG, JPEG, BMP, TGA, GIF, QOI, DDS, KTX, ASTC, PVR, PKM,
  /// HDR and PSD are all compiled in. Throws naming the call where it did not
  /// load, rather than answering a texture whose id is zero.
  static load(path: string): Texture { return new Texture(tex.loadTexture(path)); }

  static fromImage(image: Image): Texture {
    return new Texture(tex.loadTextureFromImage(image.raw));
  }

  get width(): number { return this.raw.width; }
  get height(): number { return this.raw.height; }
  get size(): Vector2 { return new Vector2(this.raw.width, this.raw.height); }
  /// Half its size, which is the origin a sprite that spins wants.
  get centre(): Vector2 { return new Vector2(this.raw.width / 2, this.raw.height / 2); }
  /// The whole of it as a source rectangle, to cut an atlas from.
  get bounds(): Rectangle { return new Rectangle(0, 0, this.raw.width, this.raw.height); }

  draw(at: Vector2, opts?: DrawTextureOptions): void {
    // The plain call, which is nearly every sprite in a frame.
    //
    // What the general path costs is `this.bounds`, which allocates a source
    // rectangle a plain draw never looks at: `??` takes its right side
    // whenever the left is absent, so every sprite paid for one. That and four
    // optional reads on a layout holding none of them were 72.5 ns a sprite
    // against C's 44.3 for the same `DrawTextureV`.
    if (opts === undefined) {
      tex.drawTextureV(this.raw, at, WHITE);
      return;
    }
    const tint = opts.tint ?? WHITE;
    const plain = opts.rotation === undefined && opts.scale === undefined
      && opts.origin === undefined;
    if (plain && opts.source === undefined) {
      tex.drawTextureV(this.raw, at, tint);
      return;
    }
    // Below the plain answer, so a draw that does not cut an atlas never
    // builds the rectangle that would say where to cut.
    const source = opts.source ?? this.bounds;
    const scale = opts.scale ?? 1;
    const dest = new Rectangle(
      at.x, at.y, Math.abs(source.width) * scale, Math.abs(source.height) * scale);
    tex.drawTexturePro(this.raw, source, dest, opts.origin ?? new Vector2(0, 0),
                       opts.rotation ?? 0, tint);
  }

  /// Stretched into a rectangle rather than placed at a point, which is what a
  /// background and a health bar want.
  drawTo(dest: Rectangle, opts: DrawTextureOptions = {}): void {
    tex.drawTexturePro(this.raw, opts.source ?? this.bounds, dest,
                       opts.origin ?? new Vector2(0, 0), opts.rotation ?? 0,
                       opts.tint ?? WHITE);
  }

  /// Nine-patch: the corners keep their size and the middle stretches, which
  /// is how a resizable panel or button skin is drawn.
  drawPatch(dest: Rectangle, patch: T.NPatchInfo, opts: DrawTextureOptions = {}): void {
    tex.drawTextureNPatch(this.raw, patch, dest, opts.origin ?? new Vector2(0, 0),
                          opts.rotation ?? 0, opts.tint ?? WHITE);
  }

  /// Smooth when scaled up. `TextureFilter` in `ferrits:raylib/raylib` names the
  /// modes; the point filter is what pixel art wants and is the default.
  filter(mode: number): this { tex.setTextureFilter(this.raw, mode); return this; }
  wrap(mode: number): this { tex.setTextureWrap(this.raw, mode); return this; }
  /// Generate the smaller copies a minified texture is sampled from, which is
  /// what stops a distant sprite shimmering.
  mipmaps(): this {
    const t = this.raw;
    tex.genTextureMipmaps(t);
    return this;
  }

  /// The pixels back off the GPU, in this texture's own format. A round trip
  /// through the driver, so it is not something to do every frame; what it is
  /// for is a screenshot of a render target and a lookup table read back.
  read(): Uint8Array {
    return gl.rlReadTexturePixels(this.raw.id, this.raw.width, this.raw.height,
                                  this.raw.format);
  }

  /// New pixels for the whole texture, or for a rectangle of it. The bytes are
  /// in the texture's own pixel format, which is RGBA8 unless it was loaded as
  /// something else.
  update(pixels: Uint8Array, area?: Rectangle): void {
    if (area === undefined) tex.updateTexture(this.raw, pixels);
    else tex.updateTextureRec(this.raw, area, pixels);
  }

  unload(): void { tex.unloadTexture(this.raw); }
}

/// Pixels in ordinary memory, which is where every operation that is not a
/// draw happens: resizing, cropping, recolouring, generating. A `Texture` is
/// the same pixels on the GPU and cannot be read back cheaply, so image work
/// belongs here and `Texture.fromImage` is the last step.
export class Image {
  readonly raw: T.Image;
  constructor(raw: T.Image) { this.raw = raw; }

  static load(path: string): Image { return new Image(tex.loadImage(path)); }
  static fromMemory(fileType: string, data: Uint8Array): Image {
    return new Image(tex.loadImageFromMemory(fileType, data, data.length));
  }
  static fromTexture(t: Texture): Image {
    return new Image(tex.loadImageFromTexture(t.raw));
  }
  /// What is on screen right now, which is how a screenshot is post-processed
  /// rather than written straight to a file. The batch is flushed first, for
  /// the reason `window.screenshot` gives.
  static fromScreen(): Image {
    gl.rlDrawRenderBatchActive();
    return new Image(tex.loadImageFromScreen());
  }

  static colour(width: number, height: number, color: Color): Image {
    return new Image(tex.genImageColor(width, height, color));
  }
  static gradient(width: number, height: number, from: Color, to: Color,
                  direction: "vertical" | "horizontal" = "vertical"): Image {
    return new Image(direction === "vertical"
      ? tex.genImageGradientLinear(width, height, 0, from, to)
      : tex.genImageGradientLinear(width, height, 90, from, to));
  }
  /// A checkerboard. The two sizes are **one square in pixels**, not how many
  /// squares there are: `Image.checked(64, 64, 8, 8, a, b)` is eight squares
  /// across, and `(64, 64, 2, 2)` is thirty-two.
  static checked(width: number, height: number, squareWidth: number,
                 squareHeight: number, a: Color, b: Color): Image {
    return new Image(tex.genImageChecked(width, height, squareWidth, squareHeight,
                                         a, b));
  }
  static noise(width: number, height: number, factor: number): Image {
    return new Image(tex.genImageWhiteNoise(width, height, factor));
  }
  static perlin(width: number, height: number, offsetX: number, offsetY: number,
                scale: number): Image {
    return new Image(tex.genImagePerlinNoise(width, height, offsetX, offsetY, scale));
  }

  get width(): number { return tex.getImageWidth(this.raw); }
  get height(): number { return tex.getImageHeight(this.raw); }
  get size(): Vector2 { return new Vector2(this.width, this.height); }
  get bounds(): Rectangle { return new Rectangle(0, 0, this.width, this.height); }
  get format(): number { return tex.getImageFormat(this.raw); }

  /// Every pixel, as RGBA bytes: four per pixel, row by row from the top. A
  /// copy this runtime owns, so nothing has to be freed afterwards.
  get pixels(): Uint8Array { return tex.loadImageColors(this.raw); }
  /// The distinct colours in it, up to a limit, as the same RGBA bytes. What
  /// a palette-swap effect reads.
  palette(max = 256): Uint8Array { return tex.loadImagePalette(this.raw, max); }

  copy(): Image { return new Image(tex.imageCopy(this.raw)); }
  /// A copy of one rectangle of it, which is how an atlas is cut up on the CPU.
  cut(area: Rectangle): Image { return new Image(tex.imageFromImage(this.raw, area)); }

  // The in-place operations, which raylib writes through an `Image *` and
  // which return `this` here so they chain.
  resize(width: number, height: number): this {
    tex.imageResize(this.raw, width, height);
    return this;
  }
  /// Nearest-neighbour, which is the one pixel art wants: the smooth resize
  /// above turns a 16-pixel sprite into porridge.
  resizeNearest(width: number, height: number): this {
    tex.imageResizeNN(this.raw, width, height);
    return this;
  }
  crop(area: Rectangle): this { tex.imageCrop(this.raw, area); return this; }
  flipH(): this { tex.imageFlipHorizontal(this.raw); return this; }
  flipV(): this { tex.imageFlipVertical(this.raw); return this; }
  rotate(degrees: number): this { tex.imageRotate(this.raw, degrees); return this; }
  tint(color: Color): this { tex.imageColorTint(this.raw, color); return this; }
  invert(): this { tex.imageColorInvert(this.raw); return this; }
  grayscale(): this { tex.imageColorGrayscale(this.raw); return this; }
  contrast(v: number): this { tex.imageColorContrast(this.raw, v); return this; }
  brightness(v: number): this { tex.imageColorBrightness(this.raw, v); return this; }
  replaceColour(from: Color, to: Color): this {
    tex.imageColorReplace(this.raw, from, to);
    return this;
  }
  /// Convert to another pixel format. `PixelFormat` in `ferrits:raylib/raylib`
  /// names them; a texture uploaded as RGBA8 is four bytes a pixel and one as
  /// `GRAYSCALE` is one.
  toFormat(format: number): this { tex.imageFormat(this.raw, format); return this; }
  alphaMask(mask: Image): this { tex.imageAlphaMask(this.raw, mask.raw); return this; }
  /// Every pixel whose **alpha** is at or below `threshold` becomes `colour`,
  /// which is the other way round from what the name suggests: it does not
  /// clear anything to transparent, it fills in what already is.
  ///
  /// What it is for is the halo. A sprite cut out of a dark background keeps
  /// dark pixels at its transparent edges, and every filtered sample near the
  /// edge picks them up; `alphaClear(WHITE, 0)` replaces them so the fringe is
  /// the sprite's colour rather than the background's.
  alphaClear(colour: Color, threshold = 0.1): this {
    tex.imageAlphaClear(this.raw, colour, threshold);
    return this;
  }

  /// Software drawing into the pixels, for the things that are cheaper on the
  /// CPU once than on the GPU every frame: baking a tilemap, compositing a
  /// sprite sheet, stamping text into a texture.
  drawImage(source: Image, at: Vector2, tint = WHITE): this {
    tex.imageDrawImage(this.raw, source.raw, at.x, at.y, tint);
    return this;
  }
  /// One rectangle of another image, placed here. What compositing a sprite
  /// sheet into one texture is written with.
  drawImageRec(source: Image, from: Rectangle, at: Vector2, tint = WHITE): this {
    tex.imageDrawImageRec(this.raw, source.raw, from, at, tint);
    return this;
  }
  drawRect(area: Rectangle, color: Color): this {
    tex.imageDrawRectangleRec(this.raw, area, color);
    return this;
  }
  drawCircle(at: Vector2, radius: number, color: Color): this {
    tex.imageDrawCircleV(this.raw, at, radius, color);
    return this;
  }
  drawLine(from: Vector2, to: Vector2, color: Color): this {
    tex.imageDrawLineV(this.raw, from, to, color);
    return this;
  }
  drawText(text: string, at: Vector2, size: number, color: Color): this {
    tex.imageDrawText(this.raw, text, at.x, at.y, size, color);
    return this;
  }

  /// Write it out. The format comes from the extension: `.png`, `.bmp`, `.tga`,
  /// `.jpg`, `.qoi`, `.raw`.
  save(path: string): boolean { return tex.exportImage(this.raw, path); }
  /// The same bytes without a file, for sending one somewhere instead.
  encode(fileType: string): Uint8Array {
    return tex.exportImageToMemory(this.raw, fileType);
  }

  toTexture(): Texture { return Texture.fromImage(this); }
  unload(): void { tex.unloadImage(this.raw); }
}

/// A texture that can be drawn into. Everything between `begin` and `end` goes
/// to it rather than to the screen, which is how a post-processing pass, a
/// minimap, a shadow map and a pixel-perfect upscale are all done.
///
/// `draw` on it is flipped vertically, because OpenGL puts the origin at the
/// bottom and every other texture here has it at the top. Getting that wrong
/// is a picture that is upside down and nothing else to go on.
export class Canvas {
  readonly raw: T.RenderTexture;
  constructor(raw: T.RenderTexture) { this.raw = raw; }

  /// `format` is a `PixelFormat` from `ferrits:raylib/raylib` for the colour
  /// attachment, RGBA8 when left out; a float format is what an HDR pass or
  /// a shader that accumulates wants.
  static create(width: number, height: number, format?: number): Canvas {
    if (format === undefined) return new Canvas(tex.loadRenderTexture(width, height));
    return new Canvas(tex.loadRenderTextureEx(width, height, format));
  }

  get width(): number { return this.raw.texture.width; }
  get height(): number { return this.raw.texture.height; }
  get texture(): Texture { return new Texture(this.raw.texture); }

  begin(): void { core.beginTextureMode(this.raw); }
  end(): void { core.endTextureMode(); }

  /// Draw into it and finish, so the pair cannot be separated by an early
  /// return in between.
  render(fn: () => void): void {
    core.beginTextureMode(this.raw);
    fn();
    core.endTextureMode();
  }

  /// Onto the screen, right way up. The negative source height is the flip.
  draw(dest: Rectangle, tint = WHITE): void {
    const t = this.raw.texture;
    tex.drawTexturePro(t, new Rectangle(0, 0, t.width, -t.height), dest,
                       new Vector2(0, 0), 0, tint);
  }

  unload(): void { tex.unloadRenderTexture(this.raw); }
}

export interface FontOptions {
  /// Pixels tall the glyphs are baked at. A font drawn much larger than this
  /// is blurry and one drawn much smaller is noisy, so bake near the size you
  /// will use. Default 32.
  size?: number;
  /// Which characters to bake. Leave it out for ASCII, which is what raylib
  /// does; give the codepoints for anything else.
  codepoints?: Int32Array;
}

export class Font {
  readonly raw: T.Font;
  constructor(raw: T.Font) { this.raw = raw; }

  /// TTF, OTF, FNT and BDF. Throws naming the call where it did not load.
  static load(path: string, opts: FontOptions = {}): Font {
    const size = opts.size ?? 32;
    if (opts.codepoints === undefined) return new Font(txt.loadFontEx(path, size, new Int32Array(0), 0));
    return new Font(txt.loadFontEx(path, size, opts.codepoints, opts.codepoints.length));
  }
  /// The one raylib carries inside itself, which is always there and needs no
  /// file: a 10-pixel bitmap font, and what `draw.text` uses by default.
  static default(): Font { return new Font(txt.getFontDefault()); }

  get baseSize(): number { return txt.getFontBaseSize(this.raw); }
  get glyphCount(): number { return txt.getFontGlyphCount(this.raw); }
  /// The atlas the glyphs were baked into, which a program that wants to draw
  /// them itself needs.
  get texture(): Texture { return new Texture(txt.getFontTexture(this.raw)); }

  measure(text: string, size = 0, spacing = -1): Vector2 {
    const px = size > 0 ? size : this.baseSize;
    return txt.measureTextEx(this.raw, text, px, spacing >= 0 ? spacing : px / 10);
  }

  unload(): void { txt.unloadFont(this.raw); }

  /// A font assembled by hand, which is raylib's three-step path: read the
  /// glyphs out of a TTF, pack them into an atlas, and put the pieces
  /// together. `Font.load` is the whole of it in one call and is what most
  /// programs want; this is for a program that edits the glyph metrics or the
  /// packing in between.
  ///
  /// The font takes the glyph and rectangle arrays over, so `unload` frees
  /// them and nothing else may.
  static build(fileData: Uint8Array, fontSize: number, codepoints: Int32Array,
               opts: { type?: number; padding?: number; packMethod?: number } = {}): Font {
    const count = new Int32Array(1);
    const glyphs = txt.loadFontData(fileData, fontSize, codepoints,
                                    opts.type ?? 0, count);
    const recs = new Int32Array(2);
    const padding = opts.padding ?? 4;
    const atlas = txt.genImageFontAtlas(glyphs, count[0]!, fontSize, padding,
                                        opts.packMethod ?? 0, recs);
    const image = new Image(T.Image.of(atlas));
    const texture = Texture.fromImage(image);
    image.unload();
    // `genImageFontAtlas` reports the rectangle array as its two 32-bit halves,
    // a pointer not fitting in one; `makeFont` puts them back together.
    const recsPtr = (recs[1]! >>> 0) * 4294967296 + (recs[0]! >>> 0);
    return new Font(T.Font.of(txt.makeFont(
      fontSize, count[0]!, padding, texture.raw.id, texture.raw.width,
      texture.raw.height, texture.raw.mipmaps, texture.raw.format,
      recsPtr, glyphs)));
  }
}

/// A program on the GPU. Two source files, or two strings, or one of each:
/// leaving one out uses raylib's own, which is what a fragment-only effect
/// wants.
export class Shader {
  readonly raw: T.Shader;
  constructor(raw: T.Shader) { this.raw = raw; }

  static load(vertexPath: string, fragmentPath: string): Shader {
    return Shader.fromSource(vertexPath === "" ? "" : core.loadFileText(vertexPath),
                             fragmentPath === "" ? "" : core.loadFileText(fragmentPath));
  }
  /// A fragment shader with raylib's own vertex shader under it, which is what
  /// a post-processing pass and a recolour want.
  static fragment(path: string): Shader {
    return Shader.load("", path);
  }
  /// From source rather than from files. An empty half is raylib's own, so
  /// `Shader.fromSource("", frag)` is a fragment-only effect.
  static fromSource(vertex: string, fragment: string): Shader {
    const v = glsl(vertex === "" ? DEFAULT_VERTEX : vertex);
    const f = glsl(fragment === "" ? DEFAULT_FRAGMENT : fragment);
    return mine(core.loadShaderFromMemory(v, f));
  }

  /// The one an animated model needs.
  ///
  /// raylib is built here with GPU skinning on, which means
  /// `Animation.pose` computes the bone matrices and the *shader* is what
  /// moves the vertices. The default shader has no bone attributes, so a
  /// model drawn with it animates its skeleton and renders its bind pose,
  /// which looks exactly like an animation that is not playing and says
  /// nothing about why.
  ///
  /// This is that shader: raylib's own vertex shader with the four bone
  /// influences per vertex applied, and its own fragment shader unless one is
  /// given. It also passes the skinned normal along as `fragNormal`, which a
  /// fragment shader that lights the model needs and raylib's default does
  /// not provide.
  ///
  ///     model.material(0).shader = Shader.skinning();
  ///
  /// The material takes it over, so it must not also be unloaded. 128 bones
  /// is the limit, which is raylib's own.
  static skinning(fragment = DEFAULT_FRAGMENT): Shader {
    const v = glsl(SKINNING_VERTEX);
    const f = glsl(fragment);
    return mine(core.loadShaderFromMemory(v, f));
  }

  /// The program's id on the GPU, which is what rlgl's own calls take.
  get id(): number { return mdl.getShaderId(this.raw); }

  /// Where a uniform lives, looked up once. Looking it up per frame is a
  /// string comparison in the driver on every draw.
  location(name: string): number { return core.getShaderLocation(this.raw, name); }
  attribute(name: string): number { return core.getShaderLocationAttrib(this.raw, name); }

  setFloat(location: number, value: number): this {
    scratchF[0] = value;
    core.setShaderValue(this.raw, location, bytesOf(scratchF, 1), 0);
    return this;
  }
  setInt(location: number, value: number): this {
    scratchI[0] = value;
    core.setShaderValue(this.raw, location, bytesOfI(scratchI, 1), 4);
    return this;
  }
  setVec2(location: number, v: Vector2): this {
    scratchF[0] = v.x;
    scratchF[1] = v.y;
    core.setShaderValue(this.raw, location, bytesOf(scratchF, 2), 1);
    return this;
  }
  setVec3(location: number, x: number, y: number, z: number): this {
    scratchF[0] = x;
    scratchF[1] = y;
    scratchF[2] = z;
    core.setShaderValue(this.raw, location, bytesOf(scratchF, 3), 2);
    return this;
  }
  setVec4(location: number, x: number, y: number, z: number, w: number): this {
    scratchF[0] = x;
    scratchF[1] = y;
    scratchF[2] = z;
    scratchF[3] = w;
    core.setShaderValue(this.raw, location, bytesOf(scratchF, 4), 3);
    return this;
  }
  setColour(location: number, c: Color): this {
    return this.setVec4(location, c.r / 255, c.g / 255, c.b / 255, c.a / 255);
  }
  /// A 4x4 matrix, which is what a light's view, a shadow map's projection and
  /// a model's own transform are passed as.
  setMatrix(location: number, m: Matrix): this {
    core.setShaderValueMatrix(this.raw, location, m);
    return this;
  }
  /// A texture in a sampler slot. raylib binds it to the next free unit at
  /// draw time, so a shader with four samplers needs four of these and no
  /// slot number.
  setTexture(location: number, t: Texture): this {
    core.setShaderValueTexture(this.raw, location, t.raw);
    return this;
  }

  // The array forms, which are one call for `n` values rather than `n` calls.
  // A `uniform vec3 lights[8]` is one `setVec3s` with twenty-four floats in
  // it; setting it a light at a time is eight round trips into the driver.
  //
  // The count is the array's length divided by the width of one element, so a
  // `Float32Array` of nine passed to `setVec3s` is three vectors. A length
  // that is not a multiple of the width is the caller's mistake and raylib
  // would read past the end of it, so it is refused here by name.

  /// `uniform float x[n]`.
  setFloats(location: number, values: Float32Array): this {
    return this.setArray(location, values, 1, 0);
  }
  /// `uniform vec2 x[n]`, as `x, y` pairs.
  setVec2s(location: number, values: Float32Array): this {
    return this.setArray(location, values, 2, 1);
  }
  /// `uniform vec3 x[n]`, as `x, y, z` triples. What a set of light positions
  /// or a palette of colours is.
  setVec3s(location: number, values: Float32Array): this {
    return this.setArray(location, values, 3, 2);
  }
  /// `uniform vec4 x[n]`.
  setVec4s(location: number, values: Float32Array): this {
    return this.setArray(location, values, 4, 3);
  }
  /// `uniform int x[n]`.
  setInts(location: number, values: Int32Array): this {
    if (values.length === 0) return this;
    core.setShaderValueV(this.raw, location,
                         new Uint8Array(values.buffer, values.byteOffset,
                                        values.length * 4),
                         4, values.length);
    return this;
  }

  private setArray(location: number, values: Float32Array, width: number,
                   type: number): this {
    if (values.length === 0) return this;
    if (values.length % width !== 0) {
      throw new Error(`a uniform array of ${width}-wide values needs a multiple`
                      + ` of ${width} floats, not ${values.length}`);
    }
    core.setShaderValueV(this.raw, location,
                         new Uint8Array(values.buffer, values.byteOffset,
                                        values.length * 4),
                         type, values.length / width);
    return this;
  }

  begin(): void { core.beginShaderMode(this.raw); }
  end(): void { core.endShaderMode(); }
  /// Draw through it and finish, so the pair cannot be separated.
  use(fn: () => void): void {
    core.beginShaderMode(this.raw);
    fn();
    core.endShaderMode();
  }

  unload(): void { core.unloadShader(this.raw); }
}

/// A shader that is the caller's, or a throw naming what happened.
///
/// raylib answers **rlgl's default shader** when a program does not compile or
/// link -- not a zero id, which is what every other loader here fails with, and
/// not an error. What that produces is a scene that draws, unlit and
/// unaffected, with the whole effect missing and nothing to say why. The link
/// error goes to the trace log and a program that is not reading its own
/// stderr never sees it.
///
/// The same is true of an empty half. `LoadShaderFromMemory("", frag)` does
/// not mean "use the default vertex shader": it compiles an empty vertex
/// shader, fails on `must write to gl_Position`, and falls back. That is what
/// `fromSource` substitutes for above.
function mine(s: T.Shader): Shader {
  if (mdl.getShaderId(s) === gl.rlGetShaderIdDefault()) {
    throw new Error("the shader did not compile or link, and raylib answered "
                    + "its own default; the reason is in the trace log");
  }
  return new Shader(s);
}


/// GLSL 330 core and GLSL ES 3.00 are one language under two headers, and
/// a page gets the second: WebGL 2 refuses `#version 330` outright, and ES
/// wants a default precision the desktop profile does not. Every shader the
/// shaped layer hands raylib goes through here, its own defaults included,
/// so a program writes the desktop header once and runs on both. One that
/// writes an ES header itself is left alone, and so is everything on a
/// desktop; the header must also be the first line, which ES holds to and
/// a desktop driver forgives.
function glsl(source: string): string {
  const trimmed = source.replace(/^\s+/, "");
  if (gl.rlGetVersion() < rlGlVersion.RL_OPENGL_ES_20) return trimmed;
  return trimmed.replace(/^#version 330[^\n]*\n/,
                         "#version 300 es\nprecision highp float;\nprecision highp int;\n");
}

/// raylib's own vertex shader, spelled out so that a program replacing half of
/// one has the other half to start from.
export const DEFAULT_VERTEX = `#version 330

in vec3 vertexPosition;
in vec2 vertexTexCoord;
in vec4 vertexColor;

uniform mat4 mvp;

out vec2 fragTexCoord;
out vec4 fragColor;

void main()
{
    fragTexCoord = vertexTexCoord;
    fragColor = vertexColor;
    gl_Position = mvp*vec4(vertexPosition, 1.0);
}
`;

// raylib's own vertex shader, with skinning. The attribute and uniform names
// are raylib's -- `LoadShader` looks each of them up by name and fills in the
// location table, so a shader that spells one differently silently loses that
// input -- and the four bones per vertex are what `UploadMesh` binds.
const SKINNING_VERTEX = `#version 330

in vec3 vertexPosition;
in vec2 vertexTexCoord;
in vec3 vertexNormal;
in vec4 vertexColor;
in vec4 vertexBoneIndices;
in vec4 vertexBoneWeights;

uniform mat4 mvp;
uniform mat4 matNormal;
uniform mat4 boneMatrices[128];

out vec2 fragTexCoord;
out vec4 fragColor;
out vec3 fragNormal;

void main()
{
    // The indices arrive as unsigned bytes read into floats, so they are whole
    // numbers in 0..255 rather than integers, and have to be turned back.
    mat4 skin = boneMatrices[int(vertexBoneIndices.x)]*vertexBoneWeights.x +
                boneMatrices[int(vertexBoneIndices.y)]*vertexBoneWeights.y +
                boneMatrices[int(vertexBoneIndices.z)]*vertexBoneWeights.z +
                boneMatrices[int(vertexBoneIndices.w)]*vertexBoneWeights.w;

    fragTexCoord = vertexTexCoord;
    fragColor = vertexColor;
    // 0.0 and not 1.0: matNormal is the inverse transpose, whose last column
    // is not zero, and a normal that picks up the model's own translation is
    // a surface lit as though it were somewhere else.
    fragNormal = normalize(vec3(matNormal*vec4(mat3(skin)*vertexNormal, 0.0)));
    gl_Position = mvp*(skin*vec4(vertexPosition, 1.0));
}
`;

/// raylib's own fragment shader, spelled out so that a program replacing it
/// has the thing it is replacing to start from.
export const DEFAULT_FRAGMENT = `#version 330

in vec2 fragTexCoord;
in vec4 fragColor;

uniform sampler2D texture0;
uniform vec4 colDiffuse;

out vec4 finalColor;

void main()
{
    finalColor = texture(texture0, fragTexCoord)*colDiffuse*fragColor;
}
`;

// One scratch each, at module scope: a uniform is set per draw and an array
// per call would be an allocation per draw.
const scratchF = new Float32Array(16);
const scratchI = new Int32Array(16);

function bytesOf(a: Float32Array, n: number): Uint8Array {
  return new Uint8Array(a.buffer, a.byteOffset, n * 4);
}

function bytesOfI(a: Int32Array, n: number): Uint8Array {
  return new Uint8Array(a.buffer, a.byteOffset, n * 4);
}
