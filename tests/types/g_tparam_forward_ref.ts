export declare namespace Shapes {
  export interface Proto {
    readonly kind: string;
  }
  export interface Wide extends Proto {
    readonly width: number;
  }
}

type Describe = <T extends Base, Base extends Shapes.Proto>(v: T, of: Base) => string;

const wide: Shapes.Wide = { kind: "wide", width: 3 };
const describe: Describe = (v: Shapes.Proto, of: Shapes.Proto) => `${v.kind}/${of.kind}`;

console.log(describe(wide, wide), wide.width);
