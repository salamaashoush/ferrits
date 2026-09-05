export class Node {
  value: string;
  constructor(value: string) {
    this.value = value;
  }
  describe(): string {
    return "right " + this.value;
  }
}

export function parse(s: string): number {
  return s.length * 10;
}

export let hits = 0;

export function hit(): void {
  hits = hits + 2;
}
