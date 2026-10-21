// tsc-rejects: TS18030
class Box {
  #values: number[] = [1, 2];
  kids: Record<string, Box> = {};
  size(key: string): number {
    return this.kids[key]?.#values.length ?? 0;
  }
}
console.log(new Box().size("salama"));
