export function makeImported(tag: string) {
  return class {
    read(): string { return tag; }
  };
}
export class ImportedBase extends makeImported("imported") {}
