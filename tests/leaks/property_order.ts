const rounds = Number(process.argv[2] ?? "500");
let total = 0;
for (let i = 0; i < rounds; i++) {
  const record: Record<string, string> = {};
  record["last"] = "value " + String(i);
  record["9"] = "nine " + String(i);
  record["1"] = "one " + String(i);
  total += Object.keys(record).length;
  total += Object.values(record).length;
  total += Object.entries(record).length;
  total += JSON.stringify(record).length;
  total += JSON.stringify(JSON.parse('{"b":{"2":2,"1":1},"3":3,"0":0}')).length;
}
console.log(total > 0);
