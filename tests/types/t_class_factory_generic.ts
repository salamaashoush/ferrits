function make<T>(value: T) {
  return class { read(): T { return value; } };
}
class Text extends make("text") {}
class Numeric extends make(42) {}
console.log(new Text().read(), new Numeric().read());

function wrapped<T>(value: T) { return make(value); }
class Wrapped extends wrapped("wrapped") {}
const arrow = <T>(value: T) => class {
  read(): T { return value; }
};
class Flag extends arrow(true) {}
console.log(new Wrapped().read(), new Flag().read());

function identity<T>(value: T) { return value; }
function twice<T>(value: T) { return [value, value]; }
const text: string = identity("identity");
const number: number = identity(7);
console.log(text, number, twice("pair").join(","));
