import { strictEqual } from "node:assert";

type Choice = "first" | "second";
type Other = "third" | "fourth";

const invalid = "Salama" as Choice;
const single = "first" as "second";
const reverse = invalid as "third";
const disjoint = invalid as Other;
const optional = invalid as Choice | undefined;

function choose(value: Choice): Other { return value as Other; }
function literal(value: Choice): "third" { return value as "third"; }

strictEqual(invalid.toUpperCase(), "SALAMA");
strictEqual(invalid, "Salama");
strictEqual(single, "first");
strictEqual(reverse, "Salama");
strictEqual(disjoint, "Salama");
strictEqual(optional, "Salama");
strictEqual(choose("second"), "second");
strictEqual(literal("first"), "first");
strictEqual([invalid, single, reverse, disjoint].join(","), "Salama,first,Salama,Salama");
console.log("string literal assertions: ok");
