import * as Shapes from "./t_qualified_deep_decl.ts";

const small: Shapes.Sizes.Small = { width: 2 };
const big: Shapes.Sizes.Wide.Big = { width: 3, depth: 4 };

console.log(Shapes.widthOf(small), big.width, big.depth);
