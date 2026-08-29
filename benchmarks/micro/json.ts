// Writing a document, which is what a handler answering data does once per
// request.
//
// This exists because the first version of `JSON.stringify` here was eight
// times slower than node's and the note above it claimed the opposite. Two
// hundred rows of six fields is about twenty-seven kilobytes, which is the
// size a page of results actually is; the numbers, the strings and the arrays
// are all in it because each turned out to cost something different.
//
// What the profile said, in order: the digits of a double were `snprintf` and
// `strtod` at rising precision until the answer read back, at about a
// microsecond each. Every property name was escaped at run time though it is a
// constant. Every byte written reloaded the buffer, the length and the
// capacity through a pointer. And a name and its value were two calls where
// the compiler knows both at once.
interface Row {
  id: number;
  name: string;
  email: string;
  active: boolean;
  score: number;
  tags: string[];
}

const rows: Row[] = [];
for (let i = 0; i < 200; i++) {
  rows.push({
    id: i,
    name: "user name " + i,
    email: "person" + i + "@example.com",
    active: i % 2 === 0,
    score: i * 1.5,
    tags: ["alpha", "beta", "gamma"],
  });
}
const doc: { count: number; items: Row[] } = { count: rows.length, items: rows };

const N = 2000;
let sink = 0;
for (let i = 0; i < 200; i++) sink += JSON.stringify(doc).length;
const start = Date.now();
for (let i = 0; i < N; i++) sink += JSON.stringify(doc).length;
console.log("json:" + (Date.now() - start));
console.log("check:" + sink);
