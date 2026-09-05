import * as Shapes from "./t_qualified_deep_decl.ts";

interface Panel extends Shapes.Sized {
  readonly label: string;
}

const small: Shapes.Sizes.Small = { width: 2 };
const big: Shapes.Sizes.Wide.Big = { width: 3, depth: 4 };
const panel: Panel = { width: 5, label: "side" };

console.log(Shapes.widthOf(small), big.width, big.depth, panel.width, panel.label);
