// An overload set whose body makes a closure. The body is compiled once per
// signature, and the arrow inside it is one node under two instantiations, so
// the two lifted functions have to be named apart.
type Ran = () => string;
const ran: Ran[] = [];

function record(label: number): void;
function record(label: string): void;
function record(label: number | string): void {
  ran.push((): string => `${label}`);
}

record(1);
record("two");
for (const r of ran) { console.log(r()); }
