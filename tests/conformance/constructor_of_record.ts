// `Object.prototype.constructor` on a `Dict` record (`Record<string, T>`)
// answers `Object`, whose `.name` is `"Object"`, matching Node rather than
// throwing `TypeError`.
const record: Record<string, number> = { a: 1 };
try {
  console.log(record.constructor.name);
} catch (error) {
  console.log((error as Error).name);
}
