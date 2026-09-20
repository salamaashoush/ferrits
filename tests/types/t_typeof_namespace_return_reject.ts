// tsc-rejects: TS2322
import * as os from "node:os";
type Cpu = ReturnType<typeof os.cpus>[number];
const speed: Cpu["speed"] = "Salama";
console.log(speed);
