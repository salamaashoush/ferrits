// `node:readline` overlay: exposes `promises` namespace (`Readline`)
// beside the native `readline` table.

import { Readline } from "./readline/promises.ts";

export const promises = {
  Readline,
};
