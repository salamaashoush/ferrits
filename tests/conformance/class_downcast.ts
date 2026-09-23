// `base as Derived`, which the builder checks the way `instanceof` does. A
// value that is the class reads as it; one that is not throws, which for a
// method it lacks is node's own `TypeError` one step later.
class Animal {
  name: string;
  constructor(name: string) {
    this.name = name;
  }
}

class Dog extends Animal {
  bark(): string {
    return this.name + " woof";
  }
}

class Cat extends Animal {}

class Ping extends Event {
  count = 3;
}

const pets: Animal[] = [new Dog("rex"), new Cat("tom")];
console.log((pets[0] as Dog).bark());
try {
  console.log((pets[1] as Dog).bark());
} catch (e) {
  console.log("threw", e instanceof TypeError);
}
const events: Event[] = [new Ping("p"), new Event("plain")];
console.log((events[0] as Ping).count);
const maybe: Animal | null = pets[0] ?? null;
console.log((maybe as Dog).bark());
