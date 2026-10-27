// The errors node's own modules raise, from `lib/internal/errors.js`. Each
// carries the code it is documented under, and prints as node prints one:
// `Error [ERR_STREAM_PUSH_AFTER_EOF]: stream.push() after EOF`, with `name`
// still the base's.
//
// Not a module a program can name. The modules under `lib/node/` that raise
// these import them from here, so an `AbortError` is one class however many
// of them make one.

export class NodeError extends Error {
  code: string;
  constructor(code: string, message: string) {
    super(message);
    this.code = code;
  }
  override toString(): string {
    return `${this.name} [${this.code}]: ${this.message}`;
  }
}

export class NodeTypeError extends TypeError {
  code: string;
  constructor(code: string, message: string) {
    super(message);
    this.code = code;
  }
  override toString(): string {
    return `${this.name} [${this.code}]: ${this.message}`;
  }
}

export class NodeRangeError extends RangeError {
  code: string;
  constructor(code: string, message: string) {
    super(message);
    this.code = code;
  }
  override toString(): string {
    return `${this.name} [${this.code}]: ${this.message}`;
  }
}

export class AbortError extends Error {
  code: string;
  constructor(message: string = "The operation was aborted", options?: { cause?: unknown }) {
    super(message, options);
    this.code = "ABORT_ERR";
    this.name = "AbortError";
  }
}

/// `received` in node's own words for an argument of the wrong type.
export function describeReceived(value: unknown): string {
  if (value === null) return " Received null";
  if (value === undefined) return " Received undefined";
  if (typeof value === "function") return ` Received function ${(value as Function).name || "<anonymous>"}`;
  if (typeof value === "object") {
    const name = (value as object).constructor?.name;
    return name ? ` Received an instance of ${name}` : " Received [object Object]";
  }
  let shown = String(value);
  if (shown.length > 28) shown = `${shown.slice(0, 25)}...`;
  if (typeof value === "string") shown = `'${shown}'`;
  return ` Received type ${typeof value} (${shown})`;
}

function oneOf(types: readonly string[]): string {
  if (types.length === 1) return types[0]!;
  if (types.length === 2) return `${types[0]} or ${types[1]}`;
  return `${types.slice(0, -1).join(", ")}, or ${types[types.length - 1]}`;
}

/// `ERR_INVALID_ARG_TYPE`, for the argument `name` that should have been one
/// of `expected`: the primitive type names node writes in lower case, and the
/// rest as classes.
export function invalidArgType(name: string, expected: string | readonly string[], actual: unknown): NodeTypeError {
  const wanted = typeof expected === "string" ? [expected] : expected;
  const primitives = ["string", "number", "bigint", "boolean", "symbol", "undefined", "object", "function"];
  const kinds = wanted.filter((t) => primitives.includes(t));
  const classes = wanted.filter((t) => !primitives.includes(t));
  const what = name.endsWith(" argument") ? name : `"${name}" ${name.includes(".") ? "property" : "argument"}`;
  let message = `The ${what} must be `;
  const parts: string[] = [];
  if (kinds.length > 0) parts.push(`${kinds.length > 1 ? "one of type" : "of type"} ${oneOf(kinds)}`);
  if (classes.length > 0) parts.push(`${classes.length > 1 ? "an instance of" : "an instance of"} ${oneOf(classes)}`);
  message += parts.join(" or ");
  message += `.${describeReceived(actual)}`;
  return new NodeTypeError("ERR_INVALID_ARG_TYPE", message);
}

export function invalidArgValue(name: string, value: unknown, reason: string = "is invalid"): NodeTypeError {
  const shown = typeof value === "string" ? `'${value}'` : String(value);
  const kind = name.includes(".") ? "property" : "argument";
  return new NodeTypeError("ERR_INVALID_ARG_VALUE", `The ${kind} '${name}' ${reason}. Received ${shown}`);
}

// node's `addNumericalSeparator`: an underscore before every three characters
// counted from the right, a leading sign left out of the count.
function addNumericalSeparator(val: string): string {
  let res = "";
  let i = val.length;
  const start = val[0] === "-" ? 1 : 0;
  for (; i >= start + 4; i -= 3) res = `_${val.slice(i - 3, i)}${res}`;
  return `${val.slice(0, i)}${res}`;
}

export function outOfRange(name: string, range: string, received: unknown): NodeRangeError {
  let shown: string;
  if (typeof received === "number") {
    if (Number.isInteger(received) && Math.abs(received) > 4294967296) shown = addNumericalSeparator(String(received));
    else if (Object.is(received, -0)) shown = "-0";
    else shown = String(received);
  } else if (typeof received === "bigint") {
    shown = String(received);
    if (received > BigInt(4294967296) || received < -BigInt(4294967296)) shown = addNumericalSeparator(shown);
    shown += "n";
  } else if (typeof received === "string") {
    shown = `'${received}'`;
  } else {
    shown = String(received);
  }
  return new NodeRangeError("ERR_OUT_OF_RANGE", `The value of "${name}" is out of range. It must be ${range}. Received ${shown}`);
}

export function unknownEncoding(encoding: unknown): NodeTypeError {
  return new NodeTypeError("ERR_UNKNOWN_ENCODING", `Unknown encoding: ${String(encoding)}`);
}

export function methodNotImplemented(method: string): NodeError {
  return new NodeError("ERR_METHOD_NOT_IMPLEMENTED", `The ${method} method is not implemented`);
}

export function multipleCallback(): NodeError {
  return new NodeError("ERR_MULTIPLE_CALLBACK", "Callback called multiple times");
}

/// Two errors that both happened, as one: the second wrapping the first in
/// an `AggregateError` that keeps the second's message and code, or either
/// alone where the other is absent or the same.
export function aggregateTwoErrors(inner: Error | null | undefined, outer: Error | null | undefined): Error | null | undefined {
  if (inner && outer && inner !== outer) {
    if (outer instanceof AggregateError) {
      outer.errors.push(inner);
      return outer;
    }
    return new AggregateError([outer, inner], outer.message);
  }
  return inner || outer;
}

