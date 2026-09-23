// The same interface as `main.ts`'s, declared again here as a module that
// never imports the other's would.
interface Settings {
  gain: number;
  name: string;
  table: number[];
}

export function describe(value: unknown): string {
  const settings = value as Settings;
  return `${settings.name} ${settings.gain} ${settings.table.join(",")}`;
}
