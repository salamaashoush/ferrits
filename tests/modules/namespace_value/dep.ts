export interface Manifest {
  name: string;
}
export const VERSION = 3;
export async function read(s: string): Promise<Manifest> {
  return { name: s };
}
export function twice(n: number): number {
  return n * 2;
}
