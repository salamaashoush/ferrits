// A setter answers nothing, so a bare `return` leaves it early.
//
// It shared a key with the getter of the same name, and the return check
// therefore read the getter's type: `return;` in a setter was refused for
// not answering the property's type, which `tsc` accepts.

class Box {
  private _text = "empty";
  private _size = 1;

  get text(): string { return this._text; }
  set text(value: string) {
    if (value.length === 0) return;
    this._text = value;
  }

  get size(): number { return this._size; }
  set size(value: number) {
    if (!(value > 0)) return;
    this._size = value;
  }
}

const box = new Box();
box.text = "";
box.size = -3;
console.log(box.text, box.size);
box.text = "written";
box.size = 42;
console.log(box.text, box.size);
