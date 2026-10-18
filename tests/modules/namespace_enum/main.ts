// An enum another file declares, read through `import * as`.
import * as backend from "./backend.ts";

const pick = (n: number) => (n === 1 ? backend.SignatureKind.Construct : backend.SignatureKind.Call);
console.log(backend.describe(pick(1)), backend.describe(pick(0)), backend.SignatureKind.Construct);
