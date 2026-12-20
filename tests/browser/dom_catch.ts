import { document } from "ferrits:dom";

let caught = false;
let cleaned = false;
try {
  document.querySelector("[");
} catch {
  caught = true;
} finally {
  cleaned = true;
}
console.log(caught && cleaned ? "dom catch: ok" : "dom catch: failed");
if (!caught || !cleaned) process.exit(1);
