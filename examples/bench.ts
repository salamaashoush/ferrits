function fib(n: number): number {
  if (n < 2) return n;
  return fib(n - 1) + fib(n - 2);
}

function mandel(width: number, height: number, limit: number): number {
  let inside: number = 0;
  for (let py = 0; py < height; py++) {
    const y0: number = py / height * 2 - 1;
    for (let px = 0; px < width; px++) {
      const x0: number = px / width * 3 - 2;
      let x: number = 0;
      let y: number = 0;
      let i: number = 0;
      while (x * x + y * y <= 4 && i < limit) {
        const xt: number = x * x - y * y + x0;
        y = 2 * x * y + y0;
        x = xt;
        i++;
      }
      if (i === limit) inside++;
    }
  }
  return inside;
}

console.log("fib(32) =", fib(32));
console.log("mandel  =", mandel(900, 900, 200));
