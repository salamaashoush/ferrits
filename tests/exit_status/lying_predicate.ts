// A `v is T` guard is a claim the program makes, not a test the compiler
// wrote, so a binding it narrows keeps the tag test at every read however
// settled the binding is, and a claim that is wrong throws rather than reading
// a number's cell as a string. node reads the property off whatever is there
// and answers `undefined`; the exit status is the same either way, and a read
// that answered a length would not be.
function isText(v: unknown): v is string { return typeof v === "number"; }
function width(v: unknown): number | undefined {
  if (isText(v)) return v.length;
  return -1;
}
let stopped = false;
let answer: number | undefined;
try {
  answer = width(5);
} catch {
  stopped = true;
}
process.exit(stopped || answer === undefined ? 3 : 0);
