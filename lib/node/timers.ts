// `node:timers`: the table under `tsllvm:internal/timers` plus `promises`.

import {
  setTimeout as setTimeoutP,
  setInterval as setIntervalP,
  setImmediate as setImmediateP,
  scheduler,
} from "node:timers/promises";

export * from "tsllvm:internal/timers";

export const promises = {
  setTimeout: setTimeoutP,
  setInterval: setIntervalP,
  setImmediate: setImmediateP,
  scheduler,
};
