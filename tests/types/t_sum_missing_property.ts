// tsc-rejects: TS2339
function size(value: ArrayBuffer | { other: number }): number {
  return value.byteLength;
}
console.log(size({ other: 1 }));
