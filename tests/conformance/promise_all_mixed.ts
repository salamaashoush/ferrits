// `Promise.all` over values some of which are promises settles each: a
// promise for what it fulfils with and every other value as it is.
const buffer: (string | Promise<string>)[] = ["salama", Promise.resolve("ashoush"), "x"];
const settled = await Promise.all(buffer);
let str = "";
for (let i = settled.length - 1; i >= 0; i--) str += settled[i];
console.log(settled, str, typeof settled[1]);
const mixed: (number | Promise<string>)[] = [1, Promise.resolve("two")];
console.log(await Promise.all(mixed));
export {};
