// Named by the main file for a type alone, which evaluates nothing, and by
// the worker's file for a value: so it is evaluated where that file is, after
// `state.ts` on the main thread and before it on a worker.
import { evaluated } from "./trace.ts";

export interface Named {
  name: string;
}

export const greeting = (who: Named): string => `hello ${who.name}`;

evaluated.push("names");
