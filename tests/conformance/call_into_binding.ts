// A call whose answer is stored straight into a module binding, a static or
// a field, with no local between: a pattern's matcher is the call that is
// never inlined away, so it is the one that shows.
export const platform: string = process.platform || "";
export const known: boolean = /^[a-z][a-z0-9]*$/.test(platform);
export const shouted: boolean = /^[A-Z]+$/.test(platform);
export const mixed = /^[a-z0-9]+$/i.test(platform);

class Probe {
  static word: boolean = /^\w+$/.test("word");
  static gap: boolean = /^\w+$/.test("two words");
  ok: boolean = /x/.test("xyz");
  no: boolean = /q/.test("xyz");
}

const probe = new Probe();
console.log(platform.length > 0, known, shouted, mixed);
console.log(Probe.word, Probe.gap, probe.ok, probe.no);
