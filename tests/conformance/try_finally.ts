function f(n: number): string {
  try {
    if (n === 0) { throw new Error("zero"); }
    return "ok:" + n;
  } catch (e) {
    return "caught:" + (e instanceof Error ? e.message : String(e));
  } finally {
    console.log("finally", n);
  }
}
console.log(f(1));
console.log(f(0));

function g(): number {
  let total = 0;
  for (let i = 0; i < 3; i++) {
    try {
      if (i === 1) { continue; }
      total = total + i;
    } finally {
      total = total + 100;
    }
  }
  return total;
}
console.log("g:", g());

try {
  try { throw new Error("inner"); } finally { console.log("inner finally"); }
} catch (e) { console.log("outer caught:", (e instanceof Error ? e.message : String(e))); }
