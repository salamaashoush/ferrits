// A module both threads import. Each thread evaluates it and has its own
// bindings, so nothing one of them writes is seen by another.
import { evaluated } from "./trace.ts";

export let count = 0;
export const log: string[] = [];

export class Tally {
  static total = 100;
  static add(n: number): number {
    Tally.total += n;
    return Tally.total;
  }
}

export function bump(who: string): number {
  count += 1;
  log.push(`${who}:${count}`);
  return count;
}

export const describe = (): string => `count=${count} log=${log.join("|")} total=${Tally.total}`;

evaluated.push("state");
