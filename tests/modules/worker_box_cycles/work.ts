import { parentPort } from "node:worker_threads";
class Box {
  next: unknown = null;
  value = 1;
}
let total = 0;
for (let i = 0; i < 5000; i++) {
  const array: unknown[] = [];
  array.push(array);
  const box = new Box();
  box.next = box;
  total += array.length + box.value;
}
parentPort!.postMessage(total);
