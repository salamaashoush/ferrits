// `return f()` out of a function that returns void, where `f` does too.
//
// `tsc` takes it: the value is `undefined` either way, and it is the usual
// way to leave early through a helper that reports. This was refused as a
// function returning a value it declared it would not.
let reports = 0;

function report(why: string): void {
  reports++;
  console.log("refused:", why);
}

function copy(width: number): void {
  if (width < 0) return report("negative width");
  if (width === 0) return report("nothing to copy");
  console.log("copied", width);
}

async function copyLater(width: number): Promise<void> {
  await Promise.resolve();
  if (width < 0) return report("negative width, later");
  console.log("copied later", width);
}

copy(-1);
copy(0);
copy(4);
await copyLater(-2);
await copyLater(2);
console.log(reports);
export {};
