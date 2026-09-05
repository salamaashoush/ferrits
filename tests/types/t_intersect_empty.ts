type Known = "content-type" | "accept";
type Custom = string & {};

function pick(name: Known | Custom, table: Record<string, string>): string {
  return table[name] ?? "";
}

const headers: Record<string, string> = { "content-type": "text/plain", "x-own": "1" };
console.log(pick("content-type", headers), pick("x-own", headers));
