function len(v: string | null | undefined): number {
  if (v === null) return -1;
  if (v === undefined) return -2;
  return v.length;
}
console.log(len("abc"), len(null), len(undefined));
