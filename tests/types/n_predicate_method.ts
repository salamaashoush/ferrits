// A type predicate over the receiver. `this is Dog` narrows the object the
// call was made on, which is the same narrowing a parameter guard makes
// applied one place over, and `Dog` is a class here so there is a type for it
// to become.
class Animal {
  legs = 4;
  isDog(): this is Dog { return this instanceof Dog; }
}
class Dog extends Animal {
  bark(): string { return "woof"; }
}
const xs: Animal[] = [new Animal(), new Dog()];
for (const a of xs) console.log(a.isDog() ? a.bark() : `legs=${a.legs}`);
