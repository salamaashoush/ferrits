// Drawing, as one object with the noun first.
//
// raylib has `DrawCircle`, `DrawCircleV`, `DrawCircleGradient`,
// `DrawCircleLines` and `DrawCircleLinesV`, which is five names for one shape
// because C has no optional arguments. Here there is `draw.circle(at, r,
// colour)` and an options bag for the rest, so what varies is written where it
// varies and the common call stays short.
//
// Every position is a `Vector2` and every colour a `Color`, both of which are
// ordinary classes that do not allocate; see `./math.ts` for the measurement.

import * as shapes from "./raw/shapes";
import * as core from "./raw/core";
import * as textmod from "./raw/text";
import { Rectangle, Vector2 } from "@ferrits/math/linear";
import { Color, BLACK } from "@ferrits/math/colors";
import { Font } from "./assets";

/// What an outline needs and a fill does not.
export interface StrokeOptions {
  /// The colour of the outline. Giving this makes the shape an outline.
  stroke?: Color;
  /// How thick, in pixels. Default 1.
  thickness?: number;
}

export interface TextOptions {
  size?: number;
  color?: Color;
  /// Extra pixels between glyphs. Default is a tenth of the size, which is
  /// what raylib's own default font is drawn with.
  spacing?: number;
  font?: Font;
  /// Rotate about `origin`, in degrees.
  rotation?: number;
  origin?: Vector2;
}

export interface RectOptions extends StrokeOptions {
  /// Corner radius as a fraction of the shorter side, `0` to `1`.
  rounded?: number;
  /// How many line segments each corner is drawn with. Default 8.
  segments?: number;
  /// Rotate about `origin`, in degrees.
  rotation?: number;
  origin?: Vector2;
  /// A vertical two-stop gradient, top to this.
  gradientTo?: Color;
}

class Draw {
  // ------------------------------------------------------------- the frame

  /// Everything drawn until `end` goes to the back buffer. `frame()` in
  /// `./loop.ts` wraps this pair for you and is what most programs use.
  begin(): void { core.beginDrawing(); }
  end(): void { core.endDrawing(); }

  /// The whole surface, in one colour. What every frame starts with.
  clear(color: Color): void { core.clearBackground(color); }

  // ------------------------------------------------------------- 2D shapes

  pixel(at: Vector2, color: Color): void { shapes.drawPixelV(at, color); }

  line(from: Vector2, to: Vector2, color: Color, thickness = 1): void {
    if (thickness === 1) shapes.drawLineV(from, to, color);
    else shapes.drawLineEx(from, to, thickness, color);
  }

  /// A run of connected segments, from a `Float32Array` of `x, y` pairs. The
  /// flat array is the point: a `Vector2[]` would be an object per vertex and
  /// a conversion on the way across, and this is already exactly what raylib's
  /// `Vector2 *` is.
  polyline(points: Float32Array, color: Color): void {
    shapes.drawLineStrip(points, points.length / 2, color);
  }

  /// A cubic Bezier from `from` to `to`, which is what a wire between two
  /// nodes in a graph editor is drawn with.
  curve(from: Vector2, to: Vector2, color: Color, thickness = 2): void {
    shapes.drawLineBezier(from, to, thickness, color);
  }

  circle(at: Vector2, radius: number, color: Color, opts?: StrokeOptions): void {
    // The call with no options, which is nearly every one. See `rect`.
    if (opts === undefined) {
      shapes.drawCircleV(at, radius, color);
      return;
    }
    if (opts.stroke !== undefined) {
      const t = opts.thickness ?? 1;
      if (t <= 1) shapes.drawCircleLinesV(at, radius, opts.stroke);
      else shapes.drawRing(at, radius - t, radius, 0, 360, 36, opts.stroke);
      return;
    }
    shapes.drawCircleV(at, radius, color);
  }

  /// A filled circle fading from the centre outwards, which is the cheapest
  /// glow there is.
  circleGradient(at: Vector2, radius: number, inner: Color, outer: Color): void {
    shapes.drawCircleGradient(at, radius, inner, outer);
  }

  ellipse(at: Vector2, radiusH: number, radiusV: number, color: Color,
          opts?: StrokeOptions): void {
    if (opts === undefined) {
      shapes.drawEllipseV(at, radiusH, radiusV, color);
      return;
    }
    if (opts.stroke !== undefined) {
      shapes.drawEllipseLinesV(at, radiusH, radiusV, opts.stroke);
      return;
    }
    shapes.drawEllipseV(at, radiusH, radiusV, color);
  }

  /// A slice of a circle, in degrees clockwise from the right.
  sector(at: Vector2, radius: number, from: number, to: number, color: Color,
         segments = 32): void {
    shapes.drawCircleSector(at, radius, from, to, segments, color);
  }

  /// An annulus, which is what a progress ring and a radial menu are.
  ring(at: Vector2, inner: number, outer: number, from: number, to: number,
       color: Color, segments = 48): void {
    shapes.drawRing(at, inner, outer, from, to, segments, color);
  }

  rect(r: Rectangle, color: Color, opts?: RectOptions): void {
    // The call with no options at all, which is nearly every one. What the
    // ergonomic name used to cost over `drawRectangleRec` was five optional
    // reads on a layout allocated to hold none of them, and a game draws
    // hundreds of these a frame: 20,944 rectangles a second against the raw
    // call's 25,714, on a scene where C itself does 26,300.
    if (opts === undefined) {
      shapes.drawRectangleRec(r, color);
      return;
    }
    const rounded = opts.rounded ?? 0;
    const segments = opts.segments ?? 8;
    if (opts.stroke !== undefined) {
      const t = opts.thickness ?? 1;
      if (rounded > 0) shapes.drawRectangleRoundedLinesEx(r, rounded, segments, t, opts.stroke);
      else shapes.drawRectangleLinesEx(r, t, opts.stroke);
      return;
    }
    if (rounded > 0) {
      shapes.drawRectangleRounded(r, rounded, segments, color);
      return;
    }
    if (opts.gradientTo !== undefined) {
      shapes.drawRectangleGradientV(r.x, r.y, r.width, r.height, color, opts.gradientTo);
      return;
    }
    if (opts.rotation !== undefined || opts.origin !== undefined) {
      shapes.drawRectanglePro(r, opts.origin ?? new Vector2(0, 0), opts.rotation ?? 0, color);
      return;
    }
    shapes.drawRectangleRec(r, color);
  }

  triangle(a: Vector2, b: Vector2, c: Vector2, color: Color,
           opts: StrokeOptions = {}): void {
    if (opts.stroke !== undefined) shapes.drawTriangleLines(a, b, c, opts.stroke);
    // raylib wants the three anticlockwise and draws nothing otherwise, which
    // is a triangle that silently is not there. Winding is checked here rather
    // than left to be discovered.
    else if ((b.x - a.x) * (c.y - a.y) - (c.x - a.x) * (b.y - a.y) > 0) {
      shapes.drawTriangle(a, c, b, color);
    } else {
      shapes.drawTriangle(a, b, c, color);
    }
  }

  /// A regular polygon: three sides is a triangle, six a hexagon, thirty-two a
  /// circle nobody can tell from one.
  poly(at: Vector2, sides: number, radius: number, rotation: number, color: Color,
       opts?: StrokeOptions): void {
    if (opts === undefined) {
      shapes.drawPoly(at, sides, radius, rotation, color);
      return;
    }
    if (opts.stroke !== undefined) {
      shapes.drawPolyLinesEx(at, sides, radius, rotation, opts.thickness ?? 1, opts.stroke);
      return;
    }
    shapes.drawPoly(at, sides, radius, rotation, color);
  }

  // ------------------------------------------------------------------ text

  text(text: string, at: Vector2, opts?: TextOptions): void {
    // The defaults written out, so a label with no options reads nothing off a
    // layout holding none of them: size 20 and its tenth for spacing, which is
    // what the general path below computes.
    if (opts === undefined) {
      textmod.drawTextDefault(text, at, 20, 2, BLACK);
      return;
    }
    const size = opts.size ?? 20;
    const color = opts.color ?? BLACK;
    const spacing = opts.spacing ?? size / 10;
    const font = opts.font === undefined ? textmod.getFontDefault() : opts.font.raw;
    if (opts.rotation !== undefined || opts.origin !== undefined) {
      textmod.drawTextPro(font, text, at, opts.origin ?? new Vector2(0, 0),
                          opts.rotation ?? 0, size, spacing, color);
      return;
    }
    textmod.drawTextEx(font, text, at, size, spacing, color);
  }

  /// The same text, centred on `at` rather than starting there. What a label
  /// on a button and a score in the middle of the screen both want.
  textCentred(text: string, at: Vector2, opts?: TextOptions): void {
    const half = this.measure(text, opts).scale(0.5);
    this.text(text, at.subtract(half), opts);
  }

  /// How wide and tall it would be. Measured through the same font and
  /// spacing the draw would use, so laying out against it cannot disagree
  /// with what appears.
  measure(text: string, opts?: TextOptions): Vector2 {
    if (opts === undefined) {
      return textmod.measureTextDefault(text, 20, 2);
    }
    const size = opts.size ?? 20;
    return textmod.measureTextEx(
      opts.font === undefined ? textmod.getFontDefault() : opts.font.raw,
      text, size, opts.spacing ?? size / 10);
  }

  /// Frames per second, in the corner, in raylib's own colours: green where it
  /// is keeping up and red where it is not.
  fps(at: Vector2): void { textmod.drawFPS(at.x, at.y); }

  // ------------------------------------------------------------- splines

  /// A smooth curve through a `Float32Array` of `x, y` pairs. `kind` picks
  /// which curve: `"linear"` joins them, `"basis"` is a B-spline that stays
  /// inside the hull, `"catmull"` passes through every point, and the two
  /// Bezier forms read control points out of the run.
  ///
  /// The flat array is the point: a `Vector2[]` would be an object per control
  /// point, and this is already exactly what raylib's `Vector2 *` is.
  spline(points: Float32Array, color: Color, thickness = 2,
         kind: "linear" | "basis" | "catmull" | "bezierQuad" | "bezierCubic"
           = "catmull"): void {
    const n = points.length / 2;
    if (kind === "linear") shapes.drawSplineLinear(points, n, thickness, color);
    else if (kind === "basis") shapes.drawSplineBasis(points, n, thickness, color);
    else if (kind === "bezierQuad") shapes.drawSplineBezierQuadratic(points, n, thickness, color);
    else if (kind === "bezierCubic") shapes.drawSplineBezierCubic(points, n, thickness, color);
    else shapes.drawSplineCatmullRom(points, n, thickness, color);
  }

  // -------------------------------------------------------- the modes

  /// Draw into a rectangle and nowhere else. What a scrolling panel needs, and
  /// what an immediate-mode UI clips its contents with.
  clip(area: Rectangle, fn: () => void): void {
    core.beginScissorMode(area.x, area.y, area.width, area.height);
    fn();
    core.endScissorMode();
  }

  /// Draw with a different blend. `BlendMode` in `ferrits:raylib/raylib` names
  /// them: `BLEND_ADDITIVE` is what makes a particle glow, `BLEND_MULTIPLIED`
  /// what makes a shadow.
  blend(mode: number, fn: () => void): void {
    core.beginBlendMode(mode);
    fn();
    core.endBlendMode();
  }

  // -------------------------------------------------------------- collision

  /// Whether a point is inside a shape. Here rather than on `Rectangle`
  /// because the circle and triangle forms have nowhere else to live.
  readonly hits: Hits = new Hits();
}

class Hits {
  rect(point: Vector2, r: Rectangle): boolean {
    return shapes.checkCollisionPointRec(point, r);
  }
  circle(point: Vector2, at: Vector2, radius: number): boolean {
    return shapes.checkCollisionPointCircle(point, at, radius);
  }
  triangle(point: Vector2, a: Vector2, b: Vector2, c: Vector2): boolean {
    return shapes.checkCollisionPointTriangle(point, a, b, c);
  }
  /// Inside a closed polygon, from a flat `x, y` array.
  poly(point: Vector2, points: Float32Array): boolean {
    return shapes.checkCollisionPointPoly(point, points, points.length / 2);
  }
  /// Between two shapes.
  rects(a: Rectangle, b: Rectangle): boolean { return shapes.checkCollisionRecs(a, b); }
  circles(a: Vector2, ra: number, b: Vector2, rb: number): boolean {
    return shapes.checkCollisionCircles(a, ra, b, rb);
  }
  circleRect(at: Vector2, radius: number, r: Rectangle): boolean {
    return shapes.checkCollisionCircleRec(at, radius, r);
  }
  /// The part two rectangles have in common, which is what a resolution step
  /// pushes back along.
  overlap(a: Rectangle, b: Rectangle): Rectangle {
    return shapes.getCollisionRec(a, b);
  }
}

export const draw = new Draw();
