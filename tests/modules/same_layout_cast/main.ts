// Two files each declaring one interface are two types with one layout, and
// a value boxed into an `unknown` as the one reads back as the other, as it
// does in node, where the assertion checks nothing. It is checked here, and
// the check is the layout rather than the declaration.
import { describe } from "./reader.ts";

interface Settings {
  gain: number;
  name: string;
  table: number[];
}

const settings: Settings = { gain: 0.5, name: "half", table: [1, 2, 3] };
console.log(describe(settings));
console.log(describe(structuredClone(settings as unknown)));
