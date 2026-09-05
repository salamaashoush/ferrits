console.log("beta evaluated");

export function name(): string {
  return "beta";
}

export class Tag {
  text: string;
  constructor(text: string) {
    this.text = text;
  }
  render(): string {
    return "<" + this.text + ">";
  }
}
