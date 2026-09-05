class Box {
  readonly label: string;
  readonly size: number;

  constructor(label: string, size: number) {
    this.label = label;
    this.size = size;
  }
}

function shout(l: Box["label"]): string {
  return l.toUpperCase();
}

function double(s: Box["size"]): number {
  return s * 2;
}

const b = new Box("side", 3);
console.log(shout(b.label), double(b.size));
