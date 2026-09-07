// tsc-rejects: TS2310
declare namespace Cycle {
  interface First extends Cycle.Second { first: number; }
  interface Second extends Cycle.First { second: number; }
}
