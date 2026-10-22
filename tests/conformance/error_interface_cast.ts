// An interface over `Error` is a view of the error, and a view is thrown as
// the error behind it: a `catch` reads back the object, and asserting it to
// the interface again reads a member the error never had as `undefined`.
interface CodedError extends Error { code?: string }

function make(): CodedError {
  const e: CodedError = new Error("boom");
  e.code = "E_SALAMA";
  return e;
}

const made = make();
console.log(made.code, made.message);

try {
  throw make();
} catch (x) {
  console.log((x as CodedError).code, (x as Error).message, x instanceof Error);
}

try {
  throw new Error("raw");
} catch (x) {
  console.log((x as CodedError).code, (x as CodedError).message);
}

try {
  JSON.parse("{");
} catch (x) {
  console.log((x as CodedError).code, (x as Error).name);
}

const plain = new Error("plain") as CodedError;
console.log(plain.code);
