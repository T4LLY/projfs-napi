import { AsyncLocalStorage } from "node:async_hooks";
import { ProjFsError } from "./errors.js";

interface CallbackScope {
  active: boolean;
  readonly parent: CallbackScope | undefined;
}

const callbackScope = new AsyncLocalStorage<CallbackScope>();

/** Track a callback whose result is needed by a pending ProjFS command. */
export function runAwaitedCallback(invoke: () => Promise<void>): Promise<void> {
  const scope: CallbackScope = { active: true, parent: callbackScope.getStore() };
  return callbackScope.run(scope, async () => {
    try {
      await invoke();
    } finally {
      // Detached async work can inherit this scope. It must not remain
      // restricted after the owning callback has settled.
      scope.active = false;
    }
  });
}

export function requireOutsideAwaitedCallback(operation: string): void {
  for (let scope = callbackScope.getStore(); scope !== undefined; scope = scope.parent) {
    if (scope.active) {
      throw new ProjFsError(
        "unavailable",
        `${operation} is unavailable inside a pending ProjFS callback (possible deadlock)`,
      );
    }
  }
}
