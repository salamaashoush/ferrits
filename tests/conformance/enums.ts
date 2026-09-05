// An enum is entirely a compile-time thing here: a member read is a constant
// and the reverse lookup is a constant array of the names.

enum Color {
  Red,
  Green,
  Blue,
}

enum Status {
  Ok = "ok",
  Failed = "failed",
}

enum Coded {
  Small = 10,
  Large = 20,
}

const chosen: Color = Color.Green;
console.log(chosen, Color.Blue);
console.log(Color[0], Color[chosen], Color[2]);
console.log(Status.Ok, Status.Failed);
console.log(Coded.Small + Coded.Large);

function describe(c: Color): string {
  return Color[c] + "(" + c + ")";
}
console.log(describe(Color.Red), describe(Color.Blue));

function ok(s: Status): boolean {
  return s === Status.Ok;
}
console.log(ok(Status.Ok), ok(Status.Failed));
