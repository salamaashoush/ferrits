// An overload answering one member of the implementation's union.
//
// The implementation answers `Knob | Dial | null`, which is a sum, and each
// overload names one member of it. The body that runs is the implementation's,
// so its answer is read down to the member the call matched; taken at the
// overload's word the sum's cell was read as a `Knob` and its fields were
// garbage. The same for statics, which also used to register every overload
// signature as the member and keep whichever came last.

class Knob { turns = 3; }
class Dial { clicks = 7; }

class Panel {
  get(kind: "knob"): Knob | null;
  get(kind: "dial"): Dial | null;
  get(kind: "none"): null;
  get(kind: "knob" | "dial" | "none"): Knob | Dial | null {
    if (kind === "knob") return new Knob();
    if (kind === "dial") return new Dial();
    return null;
  }

  static make(kind: "knob"): Knob;
  static make(kind: "dial"): Dial;
  static make(kind: "knob" | "dial"): Knob | Dial {
    return kind === "knob" ? new Knob() : new Dial();
  }
}

const panel = new Panel();
for (let i = 0; i < 3; i++) {
  const knob = panel.get("knob");
  const dial = panel.get("dial");
  console.log(knob !== null ? knob.turns : -1, dial !== null ? dial.clicks : -1,
    panel.get("none"));
}
console.log(Panel.make("knob").turns, Panel.make("dial").clicks);
