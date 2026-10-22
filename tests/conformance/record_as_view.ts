// A record goes where a layout of members that may all be absent is wanted,
// as `tsc` lets it: the layout becomes a view and each member is the
// record's key of that name, read, written, listed and spread there. A spread
// of any view copies what the object has, which may be more than its type.
interface Init {
  method?: string
  body?: string
  window?: null
}

function probe(label: string, init: Init) {
  console.log(label, "method" in init, "body" in init, init.method, init.body, init.window);
}

const name = process.argv.length > 9 ? "x" : "salama";
const record: Record<string, string> = {};
record["method"] = name;
probe("record", record);
probe("literal record", { body: "ashoush" } as Record<string, string>);

interface Plain {
  method?: string
  body?: string
}

function touch(init: Plain) {
  init.method = "PUT";
  console.log(Object.keys(init), JSON.stringify(init), { ...init });
  console.log(init);
}
const opts: Record<string, string> = { body: "salama", extra: "ashoush" };
touch(opts);
console.log(opts);

interface Runnable {
  method?: string
  body?: string
  run?(): void
}
class Settings {
  body = "salama";
  extra = 1;
  run() {}
}
function spread(init: Runnable) {
  console.log({ ...init });
}
spread(new Settings());
spread({ body: "x", run() {} });

function spreadPlain(init: Plain) {
  console.log({ ...init }, Object.keys(init));
}
spreadPlain({ body: "y" });
