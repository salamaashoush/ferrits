function parsePositive(s: string, n: number): number {
  if (n < 0) { throw new Error("negative: " + s); }
  return n * 2;
}

try {
  console.log("ok:", parsePositive("a", 21));
  console.log("bad:", parsePositive("b", -1));
  console.log("never reached");
} catch (e) {
  console.log("caught:", (e instanceof Error ? e.message : String(e)));
}

// nested, and returning out of a try
function safe(n: number): number {
  try {
    if (n === 0) { throw new Error("zero"); }
    return 100 / n;
  } catch (e) {
    return -1;
  }
}
console.log(safe(4), safe(0), safe(5));

// throw crossing a loop
function firstBad(xs: number[]): number {
  for (const x of xs) {
    try {
      if (x < 0) { throw new Error("neg"); }
    } catch (e) {
      return x;
    }
  }
  return 0;
}
console.log("firstBad:", firstBad([1, 2, -3, 4]));
