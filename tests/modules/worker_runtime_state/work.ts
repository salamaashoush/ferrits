import { parentPort, workerData } from "node:worker_threads";
import { inspect } from "node:util";

// Each round writes JSON, sorts through a comparator, formats a nested value,
// counts on its console and refuses a regular expression, all of which the
// runtime used to keep in state every thread shared.
const id = workerData as number;
let digest = 0;
for (let round = 0; round < 300; round++) {
  const doc = { id, round, name: `w${id}-${round}`, tags: ["a", "b", String(round)], nested: { n: round * 1.5 } };
  const text = JSON.stringify(doc);
  const back = JSON.parse(text) as typeof doc;
  if (back.name !== doc.name || back.nested.n !== doc.nested.n) throw new Error(`json ${text}`);
  const xs = [5, 3, 9, 1, round % 7, id];
  xs.sort((a, b) => (id % 2 === 0 ? a - b : b - a));
  digest += xs[0]!;
  const shown = inspect({ id, list: [round, { deep: [id] }] });
  if (!shown.includes(`id: ${id}`)) throw new Error(`inspect ${shown}`);
  try {
    new RegExp(`(${"a".repeat(round % 3)}`, "u");
  } catch (e) {
    if (!(e instanceof SyntaxError)) throw e;
  }
}
parentPort!.postMessage({ id, digest });
