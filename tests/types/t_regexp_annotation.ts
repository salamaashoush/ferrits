function matches(re: RegExp, s: string): boolean {
  return re.test(s);
}

function build(prefix: string): RegExp {
  return new RegExp(`^${prefix}\\d+$`);
}

const digits = build("id");
console.log(matches(digits, "id42"), matches(digits, "no"));
