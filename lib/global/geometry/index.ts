// The Geometry Interfaces as globals, which is where a page has them.
//
// `DOMMatrix` and the rest are on the global object in every browser and in
// a worker, with no module to import them from, so a program written for a
// page writes `new DOMMatrix()` and nothing else. The loader adds this file
// where one of the names is unresolved; `ferrits:geometry` is the same classes
// under a specifier.

export {
  DOMMatrix,
  DOMMatrixReadOnly,
  DOMPoint,
  DOMPointReadOnly,
  DOMQuad,
  DOMRect,
  DOMRectList,
  DOMRectReadOnly,
} from "ferrits:geometry";

export type { DOMMatrix2DInit, DOMMatrixInit, DOMPointInit, DOMQuadInit, DOMRectInit } from "ferrits:geometry";
