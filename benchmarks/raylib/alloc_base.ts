// The same import and no loop, so what the two differ by is what the loop
// allocates. See `alloc_chain.ts`.
import { Vector2 } from "@ferrits/math/linear";
import { Color } from "@ferrits/math/colors";

console.log(new Vector2(1, 2).x, new Color(1, 2, 3, 4).rgba);
