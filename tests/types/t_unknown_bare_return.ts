function absent(): unknown {
  return;
}

function explicit(): unknown {
  return undefined;
}

const closure = function(): unknown {
  return;
};

class Result {
  read(): unknown {
    return;
  }
}

console.log(absent() === undefined, explicit() === undefined);
console.log(closure() === undefined, new Result().read() === undefined);
