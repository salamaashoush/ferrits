// `process.stdout` takes a callback on `write`, called a turn after the chunk
// is out, and an `error` listener, which hears a write that failed. Its type
// is `NodeJS.WriteStream`, which a program may name.
function line(stream: NodeJS.WriteStream, text: string): void {
  stream.write(text + "\n");
}
process.stdout.on("error", (error: NodeJS.ErrnoException) => {
  if (error.code === "EPIPE") return;
  process.exitCode = 1;
});
line(process.stdout, "first");
process.stdout.write("second\n", () => {
  process.stderr.write("", () => console.log("after both"));
});
console.log("sync");
interface Sink { write(chunk: string): void }
const sink: Sink = process.stdout;
sink.write("through a witness\n");
