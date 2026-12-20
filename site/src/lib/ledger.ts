import ledger from '../data/ledger.json';

export type Verdict = 'built' | 'declared' | 'undeclared' | 'no-type' | 'no-module' | 'unclear';

export interface Row {
  realm: 'ecmascript' | 'web' | 'node' | 'ferrits';
  group: string;
  surface: string;
  name: string;
  kind: string;
  verdict: Verdict;
  reason?: string;
  edition?: number;
  proposal?: string;
  engines?: string[];
  source: 'probe' | 'table' | 'package';
  targets?: Record<string, string>;
}

export interface Counts {
  built: number;
  declared: number;
  undeclared: number;
  'no-type': number;
  'no-module': number;
  unclear: number;
  total: number;
}

export interface TargetCounts {
  built: number;
  refused: number;
  failed: number;
  probed: number;
}

export const VERDICTS: Verdict[] = ['built', 'declared', 'undeclared', 'no-type', 'no-module', 'unclear'];

export const VERDICT_LABEL: Record<Verdict, string> = {
  built: 'built: a program reaching it compiles',
  declared: 'declared and refused by name, with the reason',
  undeclared: 'refused with no line in the table behind it',
  'no-type': 'on a type that does not exist here',
  'no-module': 'on a module this compiler does not implement',
  unclear: 'known to the checker, no probe could call them',
};

export const REALMS = [
  { id: 'ecmascript', title: 'ECMAScript', blurb: 'The language and its standard library, by edition and proposal, through ES2027.' },
  { id: 'web', title: 'Web APIs', blurb: 'The globals a browser and node share: URL, fetch, streams, events, crypto.' },
  { id: 'node', title: 'Node', blurb: "Every builtin module and the globals node adds, member by member." },
  { id: 'ferrits', title: 'ferrits:', blurb: "This project's own modules, which node does not have." },
] as const;

export const data = ledger as unknown as {
  schema: number;
  compiler: { version: string };
  engines: string[];
  counts: {
    all: Counts;
    realms: Record<string, Counts>;
    editions: Record<string, { built: number; total: number }>;
    targets: Record<string, TargetCounts>;
  };
  rows: Row[];
};

export function rows(realm?: string): Row[] {
  return realm ? data.rows.filter((r) => r.realm === realm) : data.rows;
}

export function tally(rs: Row[]): Counts {
  const c: Counts = { built: 0, declared: 0, undeclared: 0, 'no-type': 0, 'no-module': 0, unclear: 0, total: rs.length };
  for (const r of rs) c[r.verdict]++;
  return c;
}

export function pct(n: number, d: number): string {
  return d === 0 ? '0%' : `${Math.round((n / d) * 100)}%`;
}

export function groupBy<K extends string>(rs: Row[], key: (r: Row) => K): Map<K, Row[]> {
  const m = new Map<K, Row[]>();
  for (const r of rs) {
    const k = key(r);
    const list = m.get(k);
    if (list) list.push(r);
    else m.set(k, [r]);
  }
  return m;
}

/** How a row is spelled for a reader: `Array.prototype.map`, `fs.readFileSync`,
 *  `URL.canParse`, or the bare name for a global. */
export function spell(r: Row): string {
  if (r.surface === '' || r.surface === 'globals' || r.surface === '(syntax)') return r.name || '(the module itself)';
  if (r.realm === 'node' && r.surface.startsWith('node:')) {
    const rest = r.surface.slice(5);
    return r.name ? `${rest}.${r.name}` : `${rest} (called)`;
  }
  if (r.realm === 'ferrits') {
    return r.surface === r.group ? r.name : `${r.surface}.${r.name}`;
  }
  return `${r.surface}.${r.name}`;
}
