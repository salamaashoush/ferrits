// A `let` written without a type or an initializer holds what is assigned to
// it, read at each place as the flow says, and `undefined` before anything is.
let first;
console.log(first);
first = 5;
console.log(first + 1);
function sum(xs: number[]): number {
  let i = 0;
  let total = 0;
  for (let n; (n = xs[i++] ?? 0) > 0;) total += n;
  return total;
}
console.log(sum([3, 2, 0, 9]));
function pick(flag: boolean): string {
  let s;
  if (flag) s = "yes";
  else s = "no";
  return s.toUpperCase();
}
console.log(pick(true), pick(false));
let either;
either = Math.random() > 2 ? "text" : 7;
console.log(typeof either);
let counter;
counter = 0;
counter++;
console.log(counter);
async function* lines(stream: ReadableStream<string>): AsyncGenerator<string> {
  const reader = stream.getReader();
  for (let step; !(step = await reader.read()).done;) yield step.value;
}
const source = new ReadableStream<string>({
  start(controller) {
    controller.enqueue("a");
    controller.enqueue("b");
    controller.close();
  },
});
(async () => {
  for await (const line of lines(source)) console.log("line", line);
})();

// An operator assignment reads the binding as the flow has it by then.
let y: number | undefined;
y = 1;
y++;
y += 2;
y *= 3;
console.log(y);
let t;
t = "a";
t += "b";
console.log(t, t.length);
let k: number | undefined = Math.random() > 2 ? 1 : undefined;
if (k !== undefined) {
  k <<= 2;
  console.log(k);
} else console.log("none");
