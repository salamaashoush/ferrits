// Two modules that each re-export a function they import from the other: a
// re-export is a live binding rather than a read, so the pair has an order.
import { shout } from "./a.ts";
import { greet, twice } from "./b.ts";

console.log(shout("salama"), greet("node"), twice("x"));
