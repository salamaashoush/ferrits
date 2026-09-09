// tsc-rejects: TS2345
class Gate {
  length = <T extends string>(value: T): number => value.length;
}
console.log(new Gate().length(42));
