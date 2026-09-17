interface User { id: number; profile?: { email?: string; address?: { city: string } } }
const users: User[] = [{ id: 1 }, { id: 2, profile: { email: "a@example.com" } }, { id: 3, profile: { address: { city: "Cairo" } } }];
for (const u of users) {
  console.log(u.id, u.profile?.email ?? "none", u.profile?.address?.city?.toUpperCase() ?? "-");
}
const cfg = { retries: 0, name: "" };
console.log(cfg.retries || 5, cfg.retries ?? 5, cfg.name || "anon");
let n: number | null = null;
n ??= 7; n ||= 1; n &&= n + 1;
console.log(n);
