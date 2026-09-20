function quotient(value: bigint, divisor: bigint): bigint {
  return BigInt.asUintN(64, value / divisor);
}

const functions = [quotient];
for (let i = 0; i < functions.length; i++) {
  let caught = false;
  try { console.log(functions[i]!(3n, 0n)); }
  catch (error) { caught = error instanceof RangeError; }
  if (!caught) throw new Error("indirect bounded return did not preserve the exception");
  console.log("bounded return exception", caught);
}
