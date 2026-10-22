// A class exported as the default by its name is the class, for `new`,
// `instanceof` and its statics, generic or not. A variable exported the same
// way is the value it held at that line.
export class Box<T> {
  static made = 0;
  v: T;
  constructor(v: T) {
    Box.made++;
    this.v = v;
  }
}
export default Box;
