interface Options {
  hold?: () => Promise<boolean>;
  name?: () => Promise<string | undefined>;
}
async function run(options: Options): Promise<string> {
  if (await options.hold?.()) return "held";
  const name = await options.name?.();
  return `free ${name ?? "anonymous"}`;
}
console.log(await run({}), await run({ hold: async () => true }), await run({ hold: async () => false, name: async () => "n" }));
export {};
