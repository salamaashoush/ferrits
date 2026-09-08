// `typeof Internal.missing` in a type, where `Internal` is a namespace import
// of a file: the export's own value type, read the way a bare name's is.
import * as Internal from "./parser.ts";
type Limit = typeof Internal.limit;
type Parse = typeof Internal.parse;
const n: Limit = Internal.limit;
const f: Parse = Internal.parse;
console.log(n + 1, f("abcd"));
