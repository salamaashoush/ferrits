export const settings = { label: makeLabel() };
function makeLabel(): string { return "imported"; }
export const factory = (options: { label: string }) => {
  return class { label: string = options.label; };
};
