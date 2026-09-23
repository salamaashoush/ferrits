// engine-lacks: wasi platform of node's to name: `navigator.platform` is built from `process.platform`, which a module answers as `wasi`
//
// Node's `navigator.platform`, from its own table over `process.platform` and
// `process.arch`.

console.log(navigator.platform);
