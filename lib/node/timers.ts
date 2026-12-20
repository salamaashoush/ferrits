// `node:timers`: the table under `ferrits:internal/timers` plus `promises`.

import {
  setTimeout as setTimeoutP,
  setInterval as setIntervalP,
  setImmediate as setImmediateP,
  scheduler,
} from "node:timers/promises";

export * from "ferrits:internal/timers";

export const promises = {
  setTimeout: setTimeoutP,
  setInterval: setIntervalP,
  setImmediate: setImmediateP,
  scheduler,
};
