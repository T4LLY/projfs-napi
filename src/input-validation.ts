import { ProjFsError } from "./errors.js";

export function requireObject(value: unknown, field: string): void {
  if (value === null || typeof value !== "object" || Array.isArray(value)) {
    throw new ProjFsError("invalidArgument", `${field} must be an object`);
  }
}

export function mapDense<T, U>(
  values: readonly T[],
  field: string,
  convert: (value: T, index: number) => U,
): U[] {
  if (!Array.isArray(values)) {
    throw new ProjFsError("invalidArgument", `${field} must be an array`);
  }
  const result = new Array<U>(values.length);
  for (let index = 0; index < result.length; index += 1) {
    if (!Object.hasOwn(values, index)) {
      throw new ProjFsError("invalidArgument", `${field}[${index}] must be present`);
    }
    result[index] = convert(values[index], index);
  }
  return result;
}
