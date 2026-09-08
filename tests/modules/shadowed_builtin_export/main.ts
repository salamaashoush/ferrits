import * as S from "./schema.ts";
import { Error as SchemaError, inside } from "./schema.ts";
console.log(S.Error("ns")(2), SchemaError("named")(3), inside());
console.log(new Error("global here").message);
