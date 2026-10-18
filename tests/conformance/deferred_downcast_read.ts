// A `const` bound to a downcast is tested where the subclass is needed: a
// field the base declares is read off whatever the value is, as node reads it.
class Type { flags: number; constructor(f: number) { this.flags = f; } }
class Iface extends Type { thisType = 5; }
function declared(i: number): Type { return i === 0 ? new Type(0) : new Iface(1); }
for (let i = 0; i < 2; i++) {
  const t = declared(i) as Iface;
  if ((t.flags & 1) !== 0) console.log("iface", t.thisType);
  else console.log("plain", t.flags);
}
