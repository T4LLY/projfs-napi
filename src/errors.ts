export type ProjFsErrorCode =
  | "native"
  | "invalidArgument"
  | "notFound"
  | "accessDenied"
  | "invalidData"
  | "cancelled"
  | "unavailable"
  | "other";

export class ProjFsError extends Error {
  readonly code: ProjFsErrorCode;

  constructor(code: ProjFsErrorCode, message: string, options?: ErrorOptions) {
    super(message, options);
    this.name = "ProjFsError";
    this.code = code;
  }
}

export function asProjFsError(error: unknown, fallbackMessage: string): ProjFsError {
  if (error instanceof ProjFsError) {
    return error;
  }
  return new ProjFsError("native", fallbackMessage, { cause: error });
}

/** Map the private native executor's admission failure at operation boundaries. */
export function asNativeOperationError(error: unknown, fallbackMessage: string): ProjFsError {
  if (error instanceof Error && "code" in error && error.code === "QueueFull") {
    return new ProjFsError("unavailable", "native operation executor queue is full", { cause: error });
  }
  return asProjFsError(error, fallbackMessage);
}
