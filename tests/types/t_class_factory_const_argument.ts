const settings = { label: makeLabel() };
function makeLabel(): string { return "configured"; }
function factory(options: { label: string }) {
  return class { label: string = options.label; };
}
class Derived extends factory(settings) {}
console.log(new Derived().label);
