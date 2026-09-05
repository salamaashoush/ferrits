// A `transferList`, which is a *move* under another name.
//
// `postMessage` copies, so a sender that keeps its value sees an unchanged
// one, and the copy is what makes two threads share no counted object. A
// buffer named in the second argument is handed over instead: its bytes move
// whole, and the sender is left with the detached buffer a transfer always
// leaves, which is what makes `byteLength` zero there afterwards.
//
// What expresses it is the memo the copy already keeps. A transferred buffer
// is filed under itself before the walk starts, so wherever the value reaches
// it the walk finds the moved buffer rather than making a copy. That is the
// same map that makes two fields holding one object arrive holding one copy,
// asked a second question.
import { Worker } from "node:worker_threads";

interface Job {
  name: string;
  bytes: ArrayBuffer;
}

const w = new Worker(new URL("./work.ts", import.meta.url));

let seen = 0;
w.on("message", (line: string) => {
  console.log(line);
  seen = seen + 1;
  if (seen === 2) w.terminate();
});
w.on("exit", (code: number) => console.log("exit=" + code));

const copied = new ArrayBuffer(4);
new Uint8Array(copied)[0] = 7;
new Uint8Array(copied)[1] = 9;
w.postMessage({ name: "copied", bytes: copied });
console.log("sender keeps " + copied.byteLength);

const moved = new ArrayBuffer(4);
new Uint8Array(moved)[0] = 1;
new Uint8Array(moved)[1] = 2;
w.postMessage({ name: "moved", bytes: moved }, [moved]);
console.log("sender lost " + moved.byteLength);
