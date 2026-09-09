class Source {
    private value = 42;
    read(): number { return this.value; }
}
type Same = Source & Source;
function read(value: Same): number { return value.read(); }
const source = new Source();
const same: Same = source;
console.log(read(same), same === source);

type Numbers = number[] & number[];
const values: Numbers = [1, 2];
console.log(values.join(","));
