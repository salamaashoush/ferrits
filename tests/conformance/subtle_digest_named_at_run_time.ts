type Algorithm = "sha1" | "sha256" | "sha512";
const WEB_NAMES: Record<Algorithm, string> = { sha1: "SHA-1", sha256: "SHA-256", sha512: "SHA-512" };
type Source = ArrayBuffer | Uint8Array<ArrayBuffer>;
async function digest(algorithm: Algorithm, data: Uint8Array): Promise<Uint8Array> {
  return new Uint8Array(await crypto.subtle.digest(WEB_NAMES[algorithm], data as Source));
}
const data = new TextEncoder().encode("hello");
for (const a of ["sha1", "sha256", "sha512"] as const) {
  const out = await digest(a, data);
  console.log(a, out.length, Buffer.from(out).toString("hex").slice(0, 16));
}
try {
  await crypto.subtle.digest(["MD-9"][0]!, data);
} catch (error) {
  console.log((error as Error).name, (error as Error).message);
}
export {};
