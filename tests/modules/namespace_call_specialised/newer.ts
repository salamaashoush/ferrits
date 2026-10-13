export interface RootManifest { name?: string }
export function names(project: { manifest: RootManifest; workspaces: { manifest: RootManifest }[] }): string {
  return [project.manifest.name, ...project.workspaces.map((w) => w.manifest.name)].join(",");
}
