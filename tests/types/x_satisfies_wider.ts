type Conf = Record<string, number>;
const c = { a: 1, b: 2 } satisfies Conf;
console.log(c.a + c.b);
