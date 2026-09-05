import { parentPort, getEnvironmentData, setEnvironmentData } from "node:worker_threads";

parentPort!.on("message", (n: number) => {
  // Its own table from here, so this is invisible to the thread that started
  // it however many turns pass.
  if (n === 1) setEnvironmentData("fromWorker", "yes");
  const level = getEnvironmentData("level") ?? "none";
  const base = getEnvironmentData("base") ?? "none";
  const late = getEnvironmentData("late") ?? "none";
  parentPort!.postMessage(level + " " + base + " " + late);
});
