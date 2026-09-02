class Fmt {
  render(v: number): string;
  render(v: string): string;
  render(v: number | string): string { return `<${v}>`; }
}
console.log(new Fmt().render(1), new Fmt().render("s"));
