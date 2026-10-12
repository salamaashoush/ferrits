interface Named {
  name: string;
  help?: string;
}
type Parser = readonly (string | Named)[] | ((s: string) => unknown);
interface Def {
  readonly name: string;
  readonly valueParser?: Parser;
}

function names(def: Def): readonly Named[] {
  const parser = def.valueParser;
  if (parser === undefined || typeof parser === "function") {
    return [];
  }
  return parser.map((v) => (typeof v === "string" ? { name: v } : v));
}

function coerce(value: string, def: Def): string {
  if (typeof def.valueParser === "function") {
    const parsed = def.valueParser(value);
    return typeof parsed === "number" ? `n${parsed}` : `s${String(parsed)}`;
  }
  const allowed = names(def);
  if (allowed.length > 0 && !allowed.some((p) => p.name === value)) {
    return `refused ${value}; one of ${allowed.map((p) => p.name).join(",")}`;
  }
  return value;
}

const defs: Record<string, Def> = {
  level: { name: "level", valueParser: ["low", "normal", "high"] },
  mixed: { name: "mixed", valueParser: ["a", { name: "b", help: "bee" }] },
  size: { name: "size", valueParser: (s) => s.length },
  free: { name: "free" },
};

for (const key of Object.keys(defs)) {
  const def = defs[key]!;
  console.log(key, coerce("high", def), coerce("b", def), names(def).length);
}
