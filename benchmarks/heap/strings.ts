// Splitting, joining and concatenating short strings, as a request parser
// does once per line.

let n = 0;
for (let i = 0; i < 300000; i++) {
  const line = `GET /items/${i} HTTP/1.1`;
  const parts = line.split(" ");
  const path = parts[1]!.split("/");
  const key = path[1]! + ":" + path[2]!;
  n += key.length + parts.join("|").length;
}
console.log(n);
