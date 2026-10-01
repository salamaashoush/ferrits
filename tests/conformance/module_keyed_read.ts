type Output = "stdout" | "stderr";

function write(to: Output, text: string): void {
  const stream = globalThis.process?.[to];
  if (stream) stream.write(text);
  else (to === "stdout" ? console.log : console.error)(text.replace(/\n$/, ""));
}

write("stdout", "out\n");
write("stderr", "err\n");
process["stdout"].write("fixed\n");
const quiet = process.argv.length > 99;
(quiet ? console.error : console.log)("chosen", 1);
(quiet && console.error || console.log)("either");

const ALGORITHMS = ["sha1", "sha512"] as const;
type Algorithm = (typeof ALGORITHMS)[number];
const match = /^(\w+)-/.exec("sha512-abc");
const algorithm = match?.[1] as Algorithm | undefined;
console.log(algorithm, algorithm !== undefined && ALGORITHMS.includes(algorithm));
const peers: Record<string, string> = { a: "optional" };
const kinds = peers as Record<string, "optional" | "required">;
console.log(kinds.a);
