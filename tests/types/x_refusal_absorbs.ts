// ferrits-refuses: declaration needs a type or an initializer
//
// One refusal, and one error for it. A construct this compiler declines
// answers the recovery type, which is assignable in both directions and
// carries every operation back to itself, so nothing after it reports a
// second error naming a type the program never wrote.
//
// Every line below would have had something to say about the `number` that
// used to stand here: an arithmetic operator, a compound assignment, an
// increment, a `??=`, a call and a `keyof`.

let held;

held = 1;
held += 2;
held++;
held ??= 3;

type Keys = keyof typeof held;
const k: Keys = "toFixed";

console.log(held, k, JSON.stringify(held));
