export let seen = 0;

export function bump(): void {
  seen = seen + 1;
}

export default function label(): string {
  return "counter";
}
