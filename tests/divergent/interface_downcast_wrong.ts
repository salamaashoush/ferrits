// irreconcilable: a field read through the wrong layout is a wrong load.
// An interface asserted to a class is checked where it is written, the test
// `instanceof` makes on the object behind it, and so is `(x as any).m()`,
// which is that assertion to the class that has `m`. node reads the missing
// field as `undefined` and throws only where the missing method is called.
interface Named {
  name: string;
}
class Full implements Named {
  name = "full";
  extra = 1;
  hidden(): number {
    return this.extra + 1;
  }
}
class Bare implements Named {
  name = "bare";
}

const values: Named[] = [new Full(), new Bare()];
for (const value of values) {
  try {
    console.log((value as Full).extra);
  } catch (e) {
    console.log("threw", e instanceof TypeError);
  }
  try {
    console.log((value as any).hidden());
  } catch (e) {
    console.log("threw", e instanceof TypeError);
  }
}
