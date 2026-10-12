function run(fail: boolean): string {
  let runError: unknown;
  try {
    if (fail) throw { code: 1, why: "no" };
  } catch (error) {
    runError ??= error;
  }
  if (runError) {
    if (runError instanceof Error) {
      throw runError;
    }
    return JSON.stringify(runError);
  }
  return "fine";
}
console.log(run(true), run(false));

function show(v: unknown): string {
  if (v && !(v instanceof Error)) {
    return JSON.stringify(v);
  }
  return "none";
}
console.log(show("text"), show(3), show([1, "two"]), show({ a: [1] }), show(null), show(new Error("e")));
