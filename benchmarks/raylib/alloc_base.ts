// The same import and no loop, so what the two differ by is what the loop
// allocates. See `alloc_chain.ts`.
import { Vector2 } from "@tsllvm/math/linear";
import { Color } from "@tsllvm/math/colors";

console.log(new Vector2(1, 2).x, new Color(1, 2, 3, 4).rgba);
