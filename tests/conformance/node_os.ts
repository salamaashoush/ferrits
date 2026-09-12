// engine-lacks: wasi a machine to describe: the platform, release, hostname and memory are the host's, and a module has none
// bun-diverges: bun's `os.cpus()` entries carry a `toJSON` beside node's three
// properties, and its `os.userInfo()` enumerates in a different order
// (`homedir, username, shell, uid, gid` against node's `uid, gid, username,
// homedir, shell`). Node is the reference the contract names, so both lines
// here are node's.
//
// `node:os`, on whatever machine this runs on.
//
// Only what is the same answer twice: `freemem`, `uptime`, `loadavg` and a
// core's current frequency all move between two readings, so what is checked
// of those is the shape rather than the value. Everything else here is fixed
// for the life of the machine, which is what makes it comparable at all.
import * as os from "node:os";

console.log(JSON.stringify(os.EOL), os.devNull);
console.log(os.arch(), os.endianness(), os.platform(), os.type());
console.log(os.release(), os.version(), os.machine());
console.log(os.hostname(), os.homedir(), os.tmpdir());
console.log(os.totalmem(), os.availableParallelism());

// `cpus()` is one entry per core with node's own three properties, and each
// entry's `times` is an object of five. The model is the same string for every
// core on every engine; the speed is the frequency governor's answer and moves
// between two readings, so only its type is checked.
const cpus = os.cpus();
console.log(cpus.length > 0, Object.keys(cpus[0]!).join(","));
console.log(Object.keys(cpus[0]!.times).join(","));
console.log(typeof cpus[0]!.speed, typeof cpus[0]!.times.user);
console.log(cpus.every((c) => c.model === cpus[0]!.model));

const user = os.userInfo();
console.log(Object.keys(user).join(","));
console.log(user.uid, user.gid, user.username, user.homedir);
console.log(typeof user.shell);

console.log(typeof os.freemem(), typeof os.uptime(), os.loadavg().length);
console.log(os.loadavg().every((n) => typeof n === "number"));
console.log(os.getPriority(process.pid) === os.getPriority());

// The constants, which are the platform's numbers under node's names. Three
// namespaces and one loose value, and reading through the chain is what the
// nesting is for.
console.log(os.constants.signals.SIGINT, os.constants.signals.SIGKILL,
            os.constants.signals.SIGTERM);
console.log(os.constants.errno.ENOENT, os.constants.errno.EACCES,
            os.constants.errno.EEXIST);
console.log(os.constants.priority.PRIORITY_NORMAL,
            os.constants.priority.PRIORITY_HIGH);
console.log(os.constants.dlopen.RTLD_LAZY, os.constants.UV_UDP_REUSEADDR);
