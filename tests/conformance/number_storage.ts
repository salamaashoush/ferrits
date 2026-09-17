function reductions(count: number): number[] {
  let signed = 0, unsigned = 0, byte = 0, word = 0;
  const snapshots: number[] = [];
  for (let i = 0; i < count; i++) {
    signed = (signed + Math.imul(i | 1, 2147483647)) | 0;
    unsigned = (unsigned + Math.imul(i | 1, -2147483648)) >>> 0;
    byte = (byte + i) & 255;
    word = (word - i) & 65535;
    if ((i & 15) === 0) snapshots.push(signed, unsigned, byte, word);
  }
  snapshots.push(signed, unsigned, byte, word);
  return snapshots;
}

function merge(count: number): number[] {
  let value = 0;
  const out: number[] = [];
  for (let i = 0; i < count; i++) {
    if ((i & 1) === 0) value = (i + 2147483648) >>> 0;
    else value = -i;
    out.push(value, value + 1, -value, value * 2, value >> 1, value >>> 1);
  }
  return out;
}

function boundaries(input: number): number[] {
  const unsigned = input >>> 0, signed = input | 0;
  const byte = input & 255, word = input & 65535;
  let a = byte, b = word, c = signed, d = unsigned;
  a += 256;
  b -= 65536;
  c -= 2147483648;
  d += 4294967296;
  return [byte, word, signed, unsigned, a, b, c, d,
    ~byte, ~word, ~signed, byte * word, signed * 2, unsigned * 2,
    signed & word, signed | unsigned, signed ^ unsigned];
}

function captured(count: number): number {
  let value = 0;
  const change = () => { value = 4294967295; };
  for (let i = 0; i < count; i++) {
    value = i & 255;
    if ((i & 1) === 0) change();
  }
  return value;
}

function caught(count: number): number {
  let value = 0;
  for (let i = 0; i < count; i++) {
    try {
      value = (value + i) & 65535;
      if (i === 16) throw new Error("width");
    } catch {
      value = 4294967295;
    }
  }
  return value;
}

async function suspended(): Promise<number> {
  let value = 255;
  await Promise.resolve();
  value += 65536;
  await Promise.resolve();
  return value;
}

for (const count of [0, 1, 2, 17, 257]) {
  console.log(reductions(count).join(","));
  console.log(merge(count).join(","));
  console.log(captured(count), caught(count));
}
for (const input of [0, -0, 127, 128, 255, 256, -128, -129, 32767, 32768,
  65535, 65536, -32768, -32769, 2147483647, 2147483648, 4294967295,
  4294967296, -2147483648, -2147483649, -4294967296, 1.5, -1.5, NaN, Infinity, -Infinity]) {
  console.log(boundaries(input).join(","));
}
console.log(Object.is(-0, -0), Object.is(-0 | 0, -0), Object.is(-0 >>> 0, -0));
suspended().then(value => console.log(value));
