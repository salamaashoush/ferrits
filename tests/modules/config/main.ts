import { readFileSync } from "node:fs";

// A config this program has never seen, read and checked at run time. The path
// is an argument where one is given, so the same binary reads any file; the
// default is the one beside this file, so the gates can run it with none.
//
// This is the shape a command-line program wants and the one that works here.
// A `.js` or `.ts` config cannot: it is code that does not exist when the
// compiler runs, so there is nothing to compile and no type to fold. Data can,
// and `JSON.parse` answers an `unknown` that has to be narrowed rather than
// asserted, which is what the checks below are.
interface Conf {
  name: string;
  port: number;
  debug: boolean;
}

function load(path: string): Conf {
  const v = JSON.parse(readFileSync(path, "utf8"));
  if (typeof v !== "object" || v === null || Array.isArray(v)) {
    throw new Error("config must be an object");
  }
  const name = v["name"];
  const port = v["port"];
  const debug = v["debug"];
  if (typeof name !== "string") throw new Error("name must be a string");
  if (typeof port !== "number") throw new Error("port must be a number");
  if (typeof debug !== "boolean") throw new Error("debug must be a boolean");
  return { name, port, debug };
}

const given = process.argv[2];
const path = given ?? import.meta.dirname + "/app.config.json";
const conf = load(path);
console.log(conf.name, conf.port, conf.debug);

// The failure path is observable too: a config of the wrong shape stops at the
// check that names the field, rather than handing a number to something that
// wanted a string.
try {
  load(import.meta.dirname + "/bad.config.json");
} catch (e) {
  console.log((e as Error).message);
}
