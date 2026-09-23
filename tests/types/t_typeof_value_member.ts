// `typeof` over a member of a value in hand: the type the property holds,
// which is `(typeof value)["member"]`, through a field, a nested object, a
// getter and a parameter.
class Mixer {
  mode: "fast" | "slow" = "fast";
  readonly gains = { left: 1, right: 0.5 };
  get level(): number { return 3; }
}

const mixer = new Mixer();
let next: typeof mixer.mode = "slow";
const right: typeof mixer.gains.right = 0.25;
const level: typeof mixer.level = 4;

function take(m: Mixer): typeof m.mode {
  return m.mode;
}

next = take(mixer);
console.log(next, right, level);
