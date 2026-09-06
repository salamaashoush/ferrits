// A template literal whose every hole is a name this already reads is itself
// a name, which is one step past the empty template a computed key took
// before. `const identifier = `${TypeId}/identifier` as const` is how a
// library builds a brand out of the one it already has, and the property
// beside it carries that spelling.
const TypeId = "~app/Thing" as const;
const identifier = `${TypeId}/identifier` as const;
const cont = `${TypeId}/cont` as const;

interface Thing {
  readonly [identifier]: string;
  readonly [cont]: number;
}

const t: Thing = { "~app/Thing/identifier": "x", "~app/Thing/cont": 2 };

console.log(t[identifier], t[cont], JSON.stringify(t));
