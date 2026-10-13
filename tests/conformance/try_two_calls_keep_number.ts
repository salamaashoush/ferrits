// A number carried into a `catch` from a `try` holding two calls that can
// throw. Each call has its own way into the handler, and what the handler
// reads has to be what the number was at the call that threw: read from the
// second call's copy when the first threw, it was the value an earlier turn
// of the loop had left there.

function first(fail: boolean): number {
  if (fail) throw new Error("first");
  return 1.5;
}
function second(n: number): number {
  if (n > 2) throw new RangeError("second");
  return 2.25;
}

let total = 0.5;
for (let i = 0; i < 6; i++) {
  total += 1.25;
  try {
    total += first(i % 2 === 1);
    total += second(i);
  } catch (e) {
    total += (e as Error).message.length / 4;
  }
  console.log(i, total);
}

function inside(turns: number): number {
  let sum = 0.25;
  for (let i = 0; i < turns; i++) {
    sum *= 1.5;
    try {
      sum += first(i === 2);
      sum += second(i);
      sum += first(i === 1);
    } catch {
      sum -= 0.125;
    }
  }
  return sum;
}
console.log(inside(1), inside(3), inside(5));
