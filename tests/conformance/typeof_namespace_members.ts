import * as os from "node:os";
import * as path from "node:path";
import { cpus as getCpus } from "node:os";

type Cpu = ReturnType<typeof os.cpus>[number];
type Parsed = ReturnType<typeof path.parse>;
type BasenameArguments = Parameters<typeof path.basename>;
type Magnitude = ReturnType<typeof Math.abs>;
type NamedCpu = ReturnType<typeof getCpus>[number];
type NestedParsed = ReturnType<typeof path.posix.parse>;
type Signal = typeof os.constants.signals.SIGINT;
type Pi = typeof Math.PI;
type MaxArguments = Parameters<typeof Math.max>;
type JoinArguments = Parameters<typeof path.join>;
type PowArguments = Parameters<typeof Math.pow>;
type Own = ReturnType<typeof Object.hasOwn>;
type IdentityArguments = Parameters<typeof Object.is>;

const cpu: Cpu = {
  model: "Salama", speed: 3000,
  times: { user: 1, nice: 2, sys: 3, idle: 4, irq: 5 },
};
const parsed: Parsed = path.parse("/home/salama/file.ts");
const args: BasenameArguments = ["/home/salama/file.ts"];
const magnitude: Magnitude = Math.abs(-2.5);
const named: NamedCpu = cpu;
const nested: NestedParsed = parsed;
const signal: Signal = 2;
const pi: Pi = 3.5;
const maximumArgs: MaxArguments = [1, 2, 3, 4];
const suffix: BasenameArguments[1] = undefined;
const joined: JoinArguments = ["salama", "file.ts"];
const power: PowArguments = [2, 3];
const own: Own = true;
const identity: IdentityArguments = [null, undefined];
console.log(cpu.model, cpu.speed, cpu.times.idle);
console.log(parsed.dir, parsed.base, args[0], magnitude);
console.log(named.model, nested.ext, signal, pi, maximumArgs.length, suffix === undefined);
console.log(path.join(joined[0]!, joined[1]!), Math.pow(power[0], power[1]), own, identity.length);
