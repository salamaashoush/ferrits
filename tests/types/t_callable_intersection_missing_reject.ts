// tsc-rejects: TS2322
interface Left { (n: number): number; label: string; }
interface Right { (n: number): number; unit: string; }
const missing: Left & Right = (n: number): number => n;
