// An object literal read at a `string`, which `tsc` answers with what any of
// its fields holds or `undefined`, as Hono's base64url helpers write it.
const decode = (str: string) => str.replace(/_|-/g, (m) => ({ _: "/", "-": "+" })[m] ?? m);
console.log(decode("salama_ashoush-x"));

const pick = (k: string) => ({ one: 1, two: 2 })[k];
console.log(pick("one"), pick("two"), pick("three"));
