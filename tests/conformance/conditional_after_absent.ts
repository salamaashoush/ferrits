// An arm that is `undefined` leaves the other to the position's hint, so a
// literal in it is typed against the interface the function answers.

interface View { version(v: string): string }
function p1(name: string): View | undefined {
  return name === "none" ? undefined : { version: (v) => `${name}@${v}` };
}
function p2(name: string): View {
  return { version: (v) => `${name}@${v}` };
}
async function p3(name: string): Promise<View> {
  return { version: (v) => `${name}@${v}` };
}
console.log(p1("a")?.version("1"), p2("b").version("2"));
p3("c").then((v) => console.log(v.version("3")));
