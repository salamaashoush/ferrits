// An array joined with an object type has no representation here, and a
// type alias nothing builds a value of needs none: it is refused where a
// value of it is made, not where it is declared.
type Callback = () => string;
type StringBuffer = (string | Promise<string>)[];
export type StringBufferWithCallbacks = StringBuffer & { callbacks: Callback[] };
const buffer: StringBuffer = ["salama", Promise.resolve("ashoush")];
const settled: string[] = await Promise.all(buffer);
console.log(buffer.length, settled.join(" "));
