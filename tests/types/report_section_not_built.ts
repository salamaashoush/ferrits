// ferrits-refuses: `sharedObjects` is in node's answer and is not built
//
// node types its diagnostic report as `object`, so a program reads one through
// an assertion, and an assertion may name a section this compiler does not
// build. Every member of it being optional, the read would answer `undefined`
// where node answers the list of libraries the process has loaded, and the
// test below would then say "not musl" on a machine that is. So the assertion
// is refused, by the name of the member, where it is written.
//
// `tests/conformance/process_report.ts` is the other half: the header a
// compiled program does answer, key for key as node answers it.

const report = process.report.getReport() as {
  header?: { glibcVersionRuntime?: string };
  sharedObjects?: string[];
};
const musl = report.header?.glibcVersionRuntime === undefined
  && (report.sharedObjects ?? []).some((path: string): boolean => path.includes("musl"));
console.log(typeof musl);
