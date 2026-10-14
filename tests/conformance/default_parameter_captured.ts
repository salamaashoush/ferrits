function inRange(range: string, includePrerelease = false): (version: string) => boolean {
  const sets = range.split("||");
  return (v) => !!sets && sets.some((set) => (includePrerelease ? set === v : set.trim() === v));
}
console.log(inRange("1 || 2")("2"), inRange("1||2", true)("2"), inRange("a")("a"));
