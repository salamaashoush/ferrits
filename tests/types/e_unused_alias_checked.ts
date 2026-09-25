// tsc-rejects: TS2339
//
// An alias is checked where it is declared, whether or not anything names it.
// It used to be read only where it was used, so a `type` naming a member that
// does not exist compiled for as long as nothing wrote the alias down again,
// and the pinned-IDL probes, which are nothing but such aliases, held no
// attribute to anything.
interface Point {
  x: number;
  y: number;
}
type Depth = Point["z"];
const p: Point = { x: 1, y: 2 };
console.log(p.x + p.y);
