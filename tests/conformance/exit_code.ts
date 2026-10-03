// exits: 3
// `process.exit()` with no code exits with `process.exitCode`, set here
// through `globalThis.process!`, and an `exit` listener sees the code an
// explicit `process.exit(code)` sets.
globalThis.process!.exitCode = 3;
process.on("exit", (code) => console.log("exit", code, process.exitCode));
console.log("set", process.exitCode);
process.exit();
