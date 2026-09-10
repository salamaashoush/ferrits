export {};

const [number, word, flag] = await Promise.all([Promise.resolve(2), "sashoush", Promise.resolve(true)]);
console.log(number + 1, word.length, flag);
const empty: [] = await Promise.all([]);
console.log(empty.length);

const input: readonly [Promise<number>, Promise<string>] = [Promise.resolve(4), Promise.resolve("value")];
const result = await Promise.all(input);
console.log(result[0] + 1, result[1].toUpperCase());

const object = { value: 7 };
const [same, text] = await Promise.all([Promise.resolve(object), Promise.resolve("kept")]);
console.log(same === object, same.value, text);

const order: string[] = [];
const completed = Promise.all([Promise.resolve(1), Promise.resolve("x")]).then(([a, b]) => {
  order.push("all");
  console.log(a, b);
});
Promise.resolve().then(() => { order.push("tick"); });
await completed;
console.log(order.join(","));

try {
  await Promise.all([Promise.resolve(1), Promise.reject(new Error("rejected"))]);
} catch (error) {
  console.log(error instanceof Error ? error.message : "wrong error");
}

console.log(result.join("|"), empty.join());
const nullable: [number, null, undefined, string?] = [1, null, undefined];
console.log(nullable.join("/"));

const nothing = await Promise.all([Promise.resolve(), Promise.resolve(3)]);
console.log(nothing.length, nothing[0] === undefined, nothing[1]);
