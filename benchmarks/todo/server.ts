// A JSON API, which is the smallest program that needs the whole HTTP layer at
// once: a route, a request body, a parse of it, a store, and a document
// written back.
//
// One file for all three engines, because `node:http` is node's own surface on
// every one of them and there is nothing to adapt. The store is in memory on
// purpose: a file per request measures the filesystem, and what is being
// measured here is the request.
//
// `GET /todos` answers the list, `GET /todos/:id` one of them, and
// `POST /todos` reads a body, parses it and appends. Every answer carries a
// `content-length`, because `end(body)` on its own knows the length.
import http from "node:http";

interface Todo {
  id: number;
  title: string;
  done: boolean;
}

const todos: Todo[] = [];
let next = 1;
for (let i = 0; i < 20; i++) {
  todos.push({ id: next++, title: "seeded task " + String(i), done: i % 3 === 0 });
}

const dec = new TextDecoder();

function send(res: http.ServerResponse, status: number, body: string): void {
  res.statusCode = status;
  res.setHeader("content-type", "application/json");
  res.end(body);
}

const server = http.createServer((req, res) => {
  const url = req.url;
  const method = req.method;

  if (method === "GET" && url === "/todos") {
    send(res, 200, JSON.stringify(todos));
    return;
  }
  if (method === "GET" && url.startsWith("/todos/")) {
    const id = Number(url.slice(7));
    for (const t of todos) {
      if (t.id === id) {
        send(res, 200, JSON.stringify(t));
        return;
      }
    }
    send(res, 404, '{"error":"not found"}');
    return;
  }
  if (method === "POST" && url === "/todos") {
    let body = "";
    req.on("data", (c) => {
      body += dec.decode(c);
    });
    req.on("end", () => {
      let title = "";
      let done = false;
      let ok = false;
      // `JSON.parse` answers an `unknown`, so every field is a test. That is
      // what a body from outside the program is, and it is what `tsc --strict`
      // asks for over `any` too.
      const parsed = JSON.parse(body);
      if (parsed !== null && typeof parsed === "object" && !Array.isArray(parsed)) {
        const t = parsed["title"];
        const d = parsed["done"];
        if (typeof t === "string") {
          title = t;
          ok = true;
        }
        if (typeof d === "boolean") done = d;
      }
      if (!ok) {
        send(res, 400, '{"error":"title is required"}');
        return;
      }
      const made: Todo = { id: next++, title, done };
      todos.push(made);
      // The list is bounded, so a long run measures the same work at the end
      // as at the start rather than a list that grew into the megabytes.
      if (todos.length > 200) todos.shift();
      send(res, 201, JSON.stringify(made));
    });
    return;
  }
  send(res, 404, '{"error":"not found"}');
});

const port = Number(process.argv[2] ?? "0");
server.listen(port, "127.0.0.1", () => {
  const a = server.address();
  console.log("listening " + String(a !== null && typeof a !== "string" ? a.port : 0));
});
