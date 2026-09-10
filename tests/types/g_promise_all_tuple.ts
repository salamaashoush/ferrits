async function main(): Promise<void> {
  const [a, b] = await Promise.all([Promise.resolve(1), Promise.resolve("x")]);
  console.log(a + 1, b.length);
}
main();
