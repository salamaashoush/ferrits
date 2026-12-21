// `node:assert/strict` overlay over `ferrits:internal/assert.strict`.
import { Assert, AssertionError } from "../assert.ts";
export { Assert, AssertionError };
export type { AssertionErrorOptions, AssertOptions } from "../assert.ts";

export const strict: Assert = new Assert({ strict: true });
