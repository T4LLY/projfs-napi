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
