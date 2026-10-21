type Pattern = readonly [string, string, RegExp | true] | "*";
const getPattern = (label: string): Pattern | null => {
  const match = label.match(/^\:([^\{\}]+)(?:\{(.+)\})?$/);
  if (match) {
    return match[2] ? [label, match[1], new RegExp(`^${match[2]}$`)] : [label, match[1], true];
  }
  return null;
};
console.log(getPattern(":id{[0-9]+}"), getPattern(":name"), getPattern("x"));
export {};
