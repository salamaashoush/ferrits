// irreconcilable: a field read through the wrong layout is a wrong load.
// `tsc` checks a method's parameter both ways round, so a handler written
// for a subclass goes where the base is handed over. The value is asked
// which class it is as it crosses, the test `x as Dog` makes, and the wrong
// one stops there. node reads the missing field as `undefined` and goes on.
class Animal {
  name = "a";
}
class Dog extends Animal {
  bark = "woof";
}
interface Handlers {
  handle(a: Animal): string;
}
const onDog = (d: Dog): string => d.bark;
const handlers: Handlers = { handle: onDog };
console.log(handlers.handle(new Dog()));
try {
  console.log(handlers.handle(new Animal()));
} catch (e) {
  console.log("threw", e instanceof TypeError);
}
