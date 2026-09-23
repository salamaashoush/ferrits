// `EventInit` is a type a program's own event init extends, and the fields
// it carries reach `Event`'s constructor from there.
interface ScoreInit extends EventInit {
  score: number;
}

class ScoreEvent extends Event {
  readonly score: number;
  constructor(type: string, init: ScoreInit) {
    super(type, { bubbles: init.bubbles, cancelable: init.cancelable });
    this.score = init.score;
  }
}

const target = new EventTarget();
target.addEventListener("score", (event: Event) => {
  const e = event as ScoreEvent;
  console.log(e.type, e.score, e.bubbles, e.cancelable);
});
target.dispatchEvent(new ScoreEvent("score", { score: 42, cancelable: true }));
