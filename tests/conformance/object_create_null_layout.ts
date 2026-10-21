// `Object.create(null)` where a layout of optional fields is wanted is an
// empty object of it, made without a prototype.
type Opts = { all: boolean; dot: boolean };
const parse = async (body: string, options: Partial<Opts> = Object.create(null)) => {
  const { all = false, dot = false } = options;
  console.log(options);
  return `${body}:${all}:${dot}`;
};
parse("x").then(console.log);
parse("y", { all: true }).then(console.log);
export {};
