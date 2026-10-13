// A static called on a class below the one that declares it runs with that
// class as `this`: a static the class declares again is the one read, an
// overridden static method is the one called, `new this()` makes one of it,
// and `this.name` is its name. The same through a value typed as the base's
// constructor, where which class it is is only known as the program runs.
export {};

class Animal {
  static kind = "animal";
  static legs = 4;
  static describe(): string {
    return this.kind + " with " + this.legs + " legs";
  }
  static create(): Animal {
    return new this();
  }
  static sound(): string {
    return "...";
  }
  static speak(): string {
    return this.kind + " says " + this.sound();
  }
  static get tag(): string {
    return "<" + this.kind + ">";
  }
  static who(): string {
    return this.name;
  }
  name(): string {
    return "Animal";
  }
}

class Dog extends Animal {
  static kind = "dog";
  static sound(): string {
    return "woof";
  }
  name(): string {
    return "Dog";
  }
}

class Bird extends Animal {
  static kind = "bird";
  static legs = 2.5;
  static get tag(): string {
    return "[" + this.kind + "]";
  }
  name(): string {
    return "Bird";
  }
}

class Puppy extends Dog {
  name(): string {
    return "Puppy";
  }
}

class Fish extends Animal {}

console.log(Animal.describe());
console.log(Dog.describe());
console.log(Bird.describe());
console.log(Puppy.describe());
console.log(Fish.describe());
console.log(
  Animal.create().name(),
  Dog.create().name(),
  Bird.create().name(),
  Puppy.create().name(),
  Fish.create().name(),
);
console.log(Animal.speak(), "|", Dog.speak(), "|", Bird.speak(), "|", Puppy.speak());
console.log(Animal.tag, Dog.tag, Bird.tag, Puppy.tag, Fish.tag);
console.log(Animal.who(), Dog.who(), Bird.who(), Puppy.who(), Fish.who());

function through(c: typeof Animal): string {
  return [c.kind, c.legs, c.describe(), c.tag, c.name, c.create().name()].join("/");
}
for (const c of [Animal, Dog, Bird, Puppy, Fish]) {
  console.log(through(c));
}

const classes: (typeof Animal)[] = [Bird, Dog];
console.log(classes.map((c) => c.speak()).join(";"));
console.log(Dog.kind, Puppy.kind, Fish.kind, Fish.legs, Bird.legs);

// A store through a value lands on whichever class the value is, each of
// these declaring the static itself.
class Tally {
  static total = 0;
  static add(n: number): number {
    this.total += n;
    return this.total;
  }
}
class Half extends Tally {
  static total = 0.5;
}
function add(c: typeof Tally, n: number): number {
  c.total += n;
  return c.add(n);
}
console.log(add(Tally, 1), add(Half, 1), Tally.total, Half.total);
