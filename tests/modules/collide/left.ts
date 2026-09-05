export class Node {
  value: number;
  constructor(value: number) {
    this.value = value;
  }
  describe(): string {
    return "left " + this.value;
  }
}

export function parse(s: string): number {
  return s.length;
}

export let hits = 0;

export function hit(): void {
  hits = hits + 1;
}
