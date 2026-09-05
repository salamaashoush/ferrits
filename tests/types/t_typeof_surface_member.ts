type Encoded = ReturnType<typeof JSON.stringify>;
type Value = Parameters<typeof JSON.parse>[0];

const text: Encoded = JSON.stringify({ a: 1 });
const source: Value = text;

console.log(text, source.length);
