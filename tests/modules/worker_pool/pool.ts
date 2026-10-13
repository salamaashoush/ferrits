// A pool of threads behind one function. Each question goes to the thread its
// number picks and comes back as a promise, so a caller sees neither.
import * as threads from "node:worker_threads";
import type { Answer, Ask, Config } from "./protocol.ts";
import { workerFile } from "./protocol.ts";

interface Slot {
  worker: threads.Worker;
  ready: boolean;
  pending: Map<number, (answer: Answer) => void>;
  heard: number[];
}

export interface Pool {
  ask(question: Ask): Promise<Answer>;
  close(): Promise<string[]>;
}

export function createPool(size: number, entry: URL = workerFile()): Pool {
  const slots: Slot[] = [];
  let seq = 0;
  for (let i = 0; i < size; i++) {
    const workerData: Config = { label: `w${i}`, scale: i + 1 };
    const worker = new threads.Worker(entry, { workerData });
    const slot: Slot = { worker, ready: false, pending: new Map(), heard: [] };
    worker.on("message", (answer: Answer) => {
      if (answer.id < 0) {
        slot.ready = true;
        return;
      }
      slot.heard.push(answer.id);
      const settle = slot.pending.get(answer.id);
      slot.pending.delete(answer.id);
      settle?.(answer);
    });
    slots.push(slot);
  }
  return {
    ask(question) {
      const id = seq++;
      const slot = slots[id % slots.length]!;
      return new Promise((resolve) => {
        slot.pending.set(id, resolve);
        slot.worker.postMessage({ ...question, id });
      });
    },
    // Each thread's answers in the order they came back, which is the order
    // its questions went out.
    async close() {
      const orders = slots.map((slot, i) => `w${i} ready=${slot.ready} heard=${slot.heard.join(",")}`);
      for (const slot of slots) await slot.worker.terminate();
      return orders;
    },
  };
}
