import * as Factory from "./barrel.ts";
class Derived extends Factory.factory() {}
const first = new Derived();
const second = new Derived();
console.log(first.read(), second.read(), Factory.calls);
class Local extends Factory.makeLocal(13) {}
console.log(new Local().value);
