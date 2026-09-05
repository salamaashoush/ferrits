interface Mapper<T> { apply(v: T): T }
class Twice implements Mapper<number> {
  apply(v: number): number { return v * 2; }
}
const m: Mapper<number> = new Twice();
console.log(m.apply(21));
