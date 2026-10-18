// A switch naming every member of an enum is exhaustive, which the check
// stage decides as tsc does, so a function whose every arm returns ends at it.
const enum Category { Warning = 0, Error = 1, Suggestion = 2, Message = 3 }
function categoryName(c: Category): string {
  switch (c) {
    case Category.Warning: return "warning";
    case Category.Error: return "error";
    case Category.Suggestion: return "suggestion";
    case Category.Message: return "message";
  }
}
console.log(categoryName(Category.Error), categoryName(Category.Message));
