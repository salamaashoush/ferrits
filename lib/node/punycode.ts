// Node's `node:punycode` (RFC 3492 Bootstring encoder/decoder + IDNA helpers).

export const version = "2.1.0";

const MAX_INT = 2147483647;
const BASE = 36;
const TMIN = 1;
const TMAX = 26;
const SKEW = 38;
const DAMP = 700;
const INITIAL_BIAS = 72;
const INITIAL_N = 128;
const DELIMITER = "-";

function ucs2Decode(str: string): number[] {
  const output: number[] = [];
  let counter = 0;
  const length = str.length;
  while (counter < length) {
    const value = str.charCodeAt(counter++);
    if (value >= 0xD800 && value <= 0xDBFF && counter < length) {
      const extra = str.charCodeAt(counter++);
      if ((extra & 0xFC00) === 0xDC00) {
        output.push(((value & 0x3FF) << 10) + (extra & 0x3FF) + 0x10000);
      } else {
        output.push(value);
        counter--;
      }
    } else {
      output.push(value);
    }
  }
  return output;
}

function ucs2Encode(codePoints: number[]): string {
  let out = "";
  for (let i = 0; i < codePoints.length; i++) {
    let cp = codePoints[i]!;
    if (cp > 0xFFFF) {
      cp -= 0x10000;
      out += String.fromCharCode(((cp >>> 10) & 0x3FF) | 0xD800);
      cp = 0xDC00 | (cp & 0x3FF);
    }
    out += String.fromCharCode(cp);
  }
  return out;
}

export const ucs2 = {
  decode: ucs2Decode,
  encode: ucs2Encode,
};

function basicToDigit(codePoint: number): number {
  if (codePoint - 0x30 < 0x0A) return codePoint - 0x16;
  if (codePoint - 0x41 < 0x1A) return codePoint - 0x41;
  if (codePoint - 0x61 < 0x1A) return codePoint - 0x61;
  return BASE;
}

function digitToBasic(digit: number, flag: number): number {
  return digit + 22 + 75 * (digit < 26 ? 1 : 0) - ((flag !== 0 ? 1 : 0) << 5);
}

function adapt(delta: number, numPoints: number, firstTime: boolean): number {
  let d = firstTime ? Math.floor(delta / DAMP) : delta >> 1;
  d += Math.floor(d / numPoints);
  let k = 0;
  const threshold = ((BASE - TMIN) * TMAX) >> 1;
  while (d > threshold) {
    d = Math.floor(d / (BASE - TMIN));
    k += BASE;
  }
  return Math.floor(k + ((BASE - TMIN + 1) * d) / (d + SKEW));
}

export function decode(input: string): string {
  const output: number[] = [];
  const inputLength = input.length;
  let i = 0;
  let n = INITIAL_N;
  let bias = INITIAL_BIAS;

  let basic = input.lastIndexOf(DELIMITER);
  if (basic < 0) basic = 0;

  for (let j = 0; j < basic; j++) {
    const ch = input.charCodeAt(j);
    if (ch >= 0x80) {
      throw new RangeError("Illegal input >= 0x80 (not a basic code point)");
    }
    output.push(ch);
  }

  for (let index = basic > 0 ? basic + 1 : 0; index < inputLength; ) {
    const oldi = i;
    for (let w = 1, k = BASE; ; k += BASE) {
      if (index >= inputLength) {
        throw new RangeError("Invalid input");
      }
      const digit = basicToDigit(input.charCodeAt(index++));
      if (digit >= BASE || digit > Math.floor((MAX_INT - i) / w)) {
        throw new RangeError("Overflow: input needs wider integers to process");
      }
      i += digit * w;
      const t = k <= bias ? TMIN : k >= bias + TMAX ? TMAX : k - bias;
      if (digit < t) break;
      const baseMinusT = BASE - t;
      if (w > Math.floor(MAX_INT / baseMinusT)) {
        throw new RangeError("Overflow: input needs wider integers to process");
      }
      w *= baseMinusT;
    }

    const outLen = output.length + 1;
    bias = adapt(i - oldi, outLen, oldi === 0);
    if (Math.floor(i / outLen) > MAX_INT - n) {
      throw new RangeError("Overflow: input needs wider integers to process");
    }
    n += Math.floor(i / outLen);
    i %= outLen;
    output.splice(i++, 0, n);
  }

  return ucs2Encode(output);
}

export function encode(input: string): string {
  const output: string[] = [];
  const codePoints = ucs2Decode(input);
  const inputLength = codePoints.length;

  let n = INITIAL_N;
  let delta = 0;
  let bias = INITIAL_BIAS;

  for (let idx = 0; idx < inputLength; idx++) {
    const cp = codePoints[idx]!;
    if (cp < 0x80) {
      output.push(String.fromCharCode(cp));
    }
  }

  const basicLength = output.length;
  let handledCPCount = basicLength;
  if (basicLength > 0) {
    output.push(DELIMITER);
  }

  while (handledCPCount < inputLength) {
    let m = MAX_INT;
    for (let idx = 0; idx < inputLength; idx++) {
      const cp = codePoints[idx]!;
      if (cp >= n && cp < m) m = cp;
    }

    const handledCPCountPlusOne = handledCPCount + 1;
    if (m - n > Math.floor((MAX_INT - delta) / handledCPCountPlusOne)) {
      throw new RangeError("Overflow: input needs wider integers to process");
    }
    delta += (m - n) * handledCPCountPlusOne;
    n = m;

    for (let idx = 0; idx < inputLength; idx++) {
      const cp = codePoints[idx]!;
      if (cp < n && ++delta > MAX_INT) {
        throw new RangeError("Overflow: input needs wider integers to process");
      }
      if (cp === n) {
        let q = delta;
        for (let k = BASE; ; k += BASE) {
          const t = k <= bias ? TMIN : k >= bias + TMAX ? TMAX : k - bias;
          if (q < t) break;
          const qMinusT = q - t;
          const baseMinusT = BASE - t;
          output.push(String.fromCharCode(digitToBasic(t + (qMinusT % baseMinusT), 0)));
          q = Math.floor(qMinusT / baseMinusT);
        }
        output.push(String.fromCharCode(digitToBasic(q, 0)));
        bias = adapt(delta, handledCPCountPlusOne, handledCPCount === basicLength);
        delta = 0;
        handledCPCount++;
      }
    }

    delta++;
    n++;
  }

  return output.join("");
}

function hasNonASCII(s: string): boolean {
  for (let i = 0; i < s.length; i++) {
    if (s.charCodeAt(i) > 0x7F) return true;
  }
  return false;
}

function splitDomainLabels(domain: string): string[] {
  const labels: string[] = [];
  let start = 0;
  for (let i = 0; i < domain.length; i++) {
    const c = domain.charCodeAt(i);
    if (c === 0x2E || c === 0x3002 || c === 0xFF0E || c === 0xFF61) {
      labels.push(domain.slice(start, i));
      start = i + 1;
    }
  }
  labels.push(domain.slice(start));
  return labels;
}

function mapDomain(str: string, fn: (label: string) => string): string {
  const atIdx = str.indexOf("@");
  let prefix = "";
  let domain = str;
  if (atIdx !== -1) {
    prefix = str.slice(0, atIdx + 1);
    domain = str.slice(atIdx + 1);
  }
  const labels = splitDomainLabels(domain);
  const mapped: string[] = [];
  for (let i = 0; i < labels.length; i++) {
    mapped.push(fn(labels[i]!));
  }
  return prefix + mapped.join(".");
}

export function toASCII(input: string): string {
  return mapDomain(input, (label) => {
    return hasNonASCII(label) ? "xn--" + encode(label) : label;
  });
}

export function toUnicode(input: string): string {
  return mapDomain(input, (label) => {
    return label.startsWith("xn--") ? decode(label.slice(4).toLowerCase()) : label;
  });
}

export default {
  version,
  ucs2,
  decode,
  encode,
  toASCII,
  toUnicode,
};
