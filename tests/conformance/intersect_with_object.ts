// `T & object` is `T` without the absence its type admits, as `T & {}` is:
// `Task["stream"] & object` is the stream an optional property holds.
interface Task {
  id: number;
  stream?: { ended: boolean; chunks: string[] };
}
function open(task: Task): Task["stream"] & object {
  const stream: Task["stream"] & object = { ended: false, chunks: [] };
  task.stream = stream;
  return stream;
}
const task: Task = { id: 1 };
const stream = open(task);
stream.chunks.push("a");
stream.ended = true;
console.log(task.stream?.ended, task.stream?.chunks.join(""), stream === task.stream);
type Named = { name: string } | undefined;
const named: Named & object = { name: "n" };
console.log(named.name);
