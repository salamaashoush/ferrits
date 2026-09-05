const SIZE = 16;
const LABEL = "box";
class Box {
  readonly size: number = SIZE;
  readonly label: string = LABEL;
}
const b = new Box();
console.log(b.size, b.label);
