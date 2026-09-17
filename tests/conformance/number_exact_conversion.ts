class Words {
  private state = 4;
  next(): number {
    this.state = (Math.imul(this.state, 1664525) + 1013904223) >>> 0;
    return this.state;
  }
}

function range(words: Words, lo: number, hi: number): number {
  return hi <= lo ? lo : lo + words.next() % (hi - lo + 1);
}

function branches(input: number): string {
  const a = input >>> 0;
  let value: number;
  if ((a & 1) === 0) value = a % 1000 + 1;
  else value = -(a % 97);
  const saved = value;
  value = a;
  const negative = -(a % 7);
  return [BigInt(saved), BigInt(value), BigInt(negative), Object.is(negative, -0),
    BigInt((a % 65535) * (a % 255) - 65536)].join(",");
}

function checked(a: number, b: number): string {
  try { return String(BigInt(a % b)); }
  catch (error) { return String(error instanceof RangeError); }
}

const words = new Words();
let sum = 0n;
for (let i = 0; i < 2000; i++) {
  sum += BigInt(range(words, 1, 1000));
  sum += BigInt(range(words, -99, -1));
  sum += BigInt(range(words, 17, 17));
}
console.log(sum);
for (const input of [0, 1, -1, 7, 97, 1000, 2147483647, 2147483648, 4294967295]) {
  console.log(branches(input), checked(input, 0), checked(input, 3));
}
for (const input of [0, -0, 0.5, -0.5, 1.5, 9007199254740992, NaN, Infinity]) {
  console.log(checked(input, 0), checked(input, 3), checked(input, Infinity));
}
