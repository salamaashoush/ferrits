class Base {
  value?: string;
}
class Child extends Base {
  declare extra?: string;
}
const rounds = Number(process.argv[2] ?? "500");
let total = 0;
for (let i = 0; i < rounds; i++) {
  const object = new Child();
  object.value = "value " + String(i);
  object.extra = "extra " + String(i);
  total += Object.keys(object).length;
  delete object.value;
  total += Object.keys(object).length;
}
console.log(total === rounds * 3);
