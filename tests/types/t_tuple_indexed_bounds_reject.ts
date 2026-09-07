// tsc-rejects: TS2493
type Missing = [number, string][2];
const missing: Missing = undefined;
