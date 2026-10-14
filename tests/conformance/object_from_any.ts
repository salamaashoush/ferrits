function count(value: object): number {
  return Object.keys(value).length;
}
const text = '{"a":1,"b":[1,2]}';
console.log(count(JSON.parse(text)), count(JSON.parse("[1,2,3]")));
const held: object = JSON.parse(text);
console.log(count(held));
