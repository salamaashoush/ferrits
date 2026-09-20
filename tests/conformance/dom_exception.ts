for (const name of ["Error", "OperationError", "AbortError", "SyntaxError", "DataCloneError",
  "QuotaExceededError", "DOMStringSizeError", "NoDataAllowedError", "ValidationError"]) {
  const error = new DOMException("Salama", name);
  console.log(error.name, error.message, error.code, error.toString(),
    error instanceof DOMException, error instanceof Error, error instanceof SyntaxError);
}
const defaults = new DOMException();
console.log(defaults.name, defaults.message, defaults.code, defaults.toString());
try { throw new DOMException("cancelled", "AbortError"); } catch (error) {
  if (error instanceof DOMException) console.log("caught", error.name, error.code);
}
