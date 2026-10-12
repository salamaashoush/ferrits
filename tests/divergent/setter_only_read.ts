// irreconcilable: a string slot cannot hold the `undefined` node reads here.
// A property with a setter and no getter reads `undefined` in node, and
// `tsc` types the read as what the setter takes. A value of that type is
// what the read has to answer here, and there is none, so it stops.
export {};

const sink = {
  seen: [] as string[],
  set last(v: string) {
    this.seen.push(v);
  },
};
sink.last = "a";
try {
  const read = sink.last;
  console.log(read === undefined);
} catch (e) {
  console.log("threw", e instanceof TypeError);
}
console.log(sink.seen.join(""));
