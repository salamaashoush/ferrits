// Web IDL's reading of a dictionary member, worded as Chrome's bindings word
// a refusal: the member and the dictionary it was read from, then what was
// wrong with the value.

function unreadable(prefix: string, member: string, dictionary: string, why: string): TypeError {
  return new TypeError(`${prefix}Failed to read the '${member}' property from '${dictionary}': ${why}`);
}

// `[EnforceRange]` on an integer type: NaN and the infinities are refused
// in words of their own, and anything else is truncated and held to the
// type's range.
export function enforceRange(value: number, member: string, dictionary: string, type: string, lo: number,
    hi: number, prefix: string): number {
  if (Number.isNaN(value)) throw unreadable(prefix, member, dictionary, `Value is not of type '${type}'.`);
  if (!Number.isFinite(value)) {
    throw unreadable(prefix, member, dictionary, `Value is infinite and not of type '${type}'.`);
  }
  const n = Math.trunc(value);
  if (n < lo || n > hi) throw unreadable(prefix, member, dictionary, `Value is outside the '${type}' value range.`);
  return n;
}

// The prefix a member of a dictionary inside another is refused under: the
// outer member named, then the inner one.
export function nested(prefix: string, member: string, dictionary: string): string {
  return `${prefix}Failed to read the '${member}' property from '${dictionary}': `;
}

// An enum member, which refuses a string the enum does not list.
export function enumMember<T extends string>(value: T, allowed: T[], member: string, dictionary: string,
    type: string, prefix: string): T {
  if (!allowed.includes(value)) {
    throw unreadable(prefix, member, dictionary, `The provided value '${value}' is not a valid enum value of type ${type}.`);
  }
  return value;
}

// A `double` member, which may not be NaN or infinite.
export function finiteDouble(value: number, member: string, dictionary: string, prefix: string): number {
  if (!Number.isFinite(value)) throw unreadable(prefix, member, dictionary, "The provided double value is non-finite.");
  return value;
}
