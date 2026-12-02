/**
 * @typedef {object} Pt
 * @property {number} x
 * @property {number} y
 * @property {Pt | null} next
 */

/** @type {Int32Array} */
let scratch;

/**
 * @param {number} n
 */
function ensure(n) {
  if (!scratch || scratch.length < n) {
    scratch = new Int32Array(n);
  }
}

/**
 * @param {ArrayLike<number>} coords
 * @param {number} [scale=1]
 * @returns {number[]}
 */
export function sumPairs(coords, scale = 1) {
  const n = coords.length >> 1;
  ensure(n);
  /** @type {number[]} */
  const out = [];
  for (let i = 0; i < n; i++) {
    const x = coords[i * 2] * scale;
    const y = coords[i * 2 + 1] * scale;
    scratch[i] = (x + y) | 0;
    out.push(scratch[i]);
  }
  return out;
}

/**
 * @param {number} x
 * @param {number} y
 * @returns {Pt}
 */
export function makeList(x, y) {
  /** @type {Pt} */
  const b = { x: x + 1, y: y + 1, next: null };
  /** @type {Pt} */
  const a = { x, y, next: b };
  return a;
}
