// A function's own properties cross a module boundary with it: the importer
// reads and writes the members the declaring file assigned, on the one value
// both files name.
import { route, tagged } from "./route.ts";

console.log(route("/x"), route("/y"), route.hits, route.prefix);
route.prefix = "/v2";
console.log(route("/z"), route);
console.log(tagged("hi"), tagged);
