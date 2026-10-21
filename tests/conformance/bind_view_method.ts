// A method read off an interface and bound, called or applied with the value
// it was read off: the receiver is the object behind the view, whichever class
// it is.
interface Shape {
  name: string;
  area(scale: number): number;
}
class Square implements Shape {
  name = "square";
  side: number;
  constructor(side: number) {
    this.side = side;
  }
  area(scale: number): number {
    return this.side * this.side * scale;
  }
}
class Circle implements Shape {
  name = "circle";
  r: number;
  constructor(r: number) {
    this.r = r;
  }
  area(scale: number): number {
    return Math.round(Math.PI * this.r * this.r * scale);
  }
}
function measure(shape: Shape): string {
  const bound = shape.area.bind(shape);
  return `${shape.name} ${shape.area(1)} ${bound(2)} ${shape.area.call(shape, 3)} ${shape.area.apply(shape, [4])}`;
}
console.log(measure(new Square(3)));
console.log(measure(new Circle(2)));
