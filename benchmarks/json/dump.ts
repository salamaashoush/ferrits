// The corpus, written once so that every engine and the serde reference all
// parse the same bytes.
//
// Three documents, because a parser is three different programs depending on
// what is in front of it: an API body is small and mostly names, a feed is
// mostly strings with escapes and non-ASCII in them, and a table of readings
// is mostly numbers. Optimising one of those tells you nothing about the
// other two.
import { writeFileSync, mkdirSync } from "node:fs";

interface Meta {
  created: string;
  weight: number;
}
interface Row {
  id: number;
  name: string;
  email: string;
  active: boolean;
  score: number;
  tags: string[];
  meta: Meta;
}
interface Post {
  id: number;
  author: string;
  body: string;
  quoted: string;
  lang: string;
}

const dir = process.argv[2];
mkdirSync(dir, { recursive: true });

const rows: Row[] = [];
for (let i = 0; i < 50; i++) {
  rows.push({
    id: i,
    name: "user name " + i,
    email: "person" + i + "@example.com",
    active: i % 2 === 0,
    score: i * 1.5,
    tags: ["alpha", "beta", "gamma"],
    meta: { created: "2024-01-01T00:00:00Z", weight: i / 7 },
  });
}
writeFileSync(dir + "/api.json", JSON.stringify(rows));

const posts: Post[] = [];
for (let i = 0; i < 4000; i++) {
  posts.push({
    id: i,
    author: "author_" + i,
    body: "the quick brown fox jumps over the lazy dog, again and again, " + i,
    quoted: 'he said "hello\tworld" and left\\',
    lang: i % 3 === 0 ? "naïve café — résumé" : "plain ascii text",
  });
}
writeFileSync(dir + "/text.json", JSON.stringify(posts));

const grid: number[][] = [];
for (let i = 0; i < 300; i++) {
  const row: number[] = [];
  for (let j = 0; j < 500; j++) {
    row.push(((i * 500 + j) % 977) / 7 + (j % 13) * 1e-4);
  }
  grid.push(row);
}
writeFileSync(dir + "/num.json", JSON.stringify(grid));
