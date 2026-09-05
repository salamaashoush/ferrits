type Opts = { retries?: number; name?: string };
function run({ retries = 3, name = "job" }: Opts): string { return `${name}:${retries}`; }
console.log(run({}), run({ retries: 1 }));
