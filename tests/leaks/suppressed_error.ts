const rounds = Number(process.argv[2] ?? "500");
let total = 0;
for (let i = 0; i < rounds; i++) {
  const payload = { value: i };
  const error = new SuppressedError(payload, undefined, "error " + String(i));
  error.suppressed = error;
  total += (error.error as { value: number }).value;
}
console.log(total > 0);
