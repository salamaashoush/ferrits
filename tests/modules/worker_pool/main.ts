// A pool of two `node:worker_threads` workers answering several questions.
// Which thread answers first is a schedule, so what is printed is each answer
// under its question and, for each thread, the order its own answers came
// back in.
import { createPool } from "./pool.ts";
import type { Ask } from "./protocol.ts";

const questions: Ask[] = [
  { op: "square", n: 2 },
  { op: "name", text: "a" },
  { op: "square", n: 3 },
  { op: "name", text: "b" },
  { op: "square", n: 4 },
  { op: "name", text: "c" },
  { op: "name", text: "d" },
];

const pool = createPool(2);
const answers = await Promise.all(questions.map((q) => pool.ask(q)));
for (const answer of answers) console.log(answer.id, answer.from, answer.value);
for (const line of await pool.close()) console.log(line);
