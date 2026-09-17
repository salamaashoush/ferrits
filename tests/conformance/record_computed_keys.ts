enum Level { Debug, Info, Warn }
const names: Record<Level, string> = { [Level.Debug]: "D", [Level.Info]: "I", [Level.Warn]: "W" };
class Logger {
  lines: string[] = [];
  constructor(private min: Level = Level.Info) {}
  log(l: Level, msg: string, ...extra: (string | number)[]) {
    if (l < this.min) return;
    this.lines.push(`[${names[l]}] ${msg}${extra.length ? " " + extra.join(" ") : ""}`);
  }
}
const lg = new Logger();
lg.log(Level.Debug, "hidden"); lg.log(Level.Info, "started", 1, "two"); lg.log(Level.Warn, "careful");
console.log(lg.lines.join("\n"), Level[2], Level.Warn);
