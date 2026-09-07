import * as Values from "./values.ts";
class Derived extends Values.factory(Values.settings) {}
console.log(new Derived().label);
