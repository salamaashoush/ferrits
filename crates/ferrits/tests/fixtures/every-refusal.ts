type Small = { x: number };

function widened(): Small {
  const big = { x: 1, z: 2 };
  return big;
}

function first(): number {
  const a = { ...widened() };
  return a.x;
}

function second(): number {
  console.log({ ...widened() });
  console.log("between");
  console.log({ ...widened() });
  return 2;
}

class Holder {
  held(): number {
    console.log({ ...widened() });
    return 3;
  }
}

const lambda = (): number => {
  console.log({ ...widened() });
  return 4;
};

console.log(first(), second(), new Holder().held(), lambda());
console.log({ ...widened() });
console.log("after");
console.log({ ...widened() });
