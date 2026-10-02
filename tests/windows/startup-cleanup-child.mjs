import assert from "node:assert/strict";
import { pathToFileURL } from "node:url";

const publicEntry = process.env.PROJFS_WINDOWS_TEST_ENTRY;
if (!publicEntry) {
  throw new Error("PROJFS_WINDOWS_TEST_ENTRY is required");
}

const scenario = process.argv[2];
const { createProvider } = await import(pathToFileURL(publicEntry).href);
const notificationHandler = () => {};
let expectedMessage;
const options = {
  root: "C:\\projfs-c2-root",
  backing: {},
  notifications: { handler: notificationHandler },
};

switch (scenario) {
  case "invalid-pool":
    options.poolThreadCount = -1;
    expectedMessage = "ProviderOptions.poolThreadCount must be an unsigned 32-bit integer";
    break;
  case "invalid-notifications-and-pool":
    options.notifications = { handler: null };
    options.poolThreadCount = -1;
    expectedMessage = "ProviderOptions.notifications.handler must be a function";
    break;
  case "invalid-concurrent":
    options.concurrentThreadCount = 0x1_0000_0000;
    expectedMessage = "ProviderOptions.concurrentThreadCount must be an unsigned 32-bit integer";
    break;
  case "invalid-negative-cache":
    options.negativePathCache = "yes";
    expectedMessage = "ProviderOptions.negativePathCache must be a boolean";
    break;
  case "invalid-negative-cache-combined":
    options.negativePathCache = "yes";
    options.diagnostics = { handler() {} };
    expectedMessage = "ProviderOptions.negativePathCache must be a boolean";
    break;
  case "invalid-diagnostics":
    options.diagnostics = { handler: null };
    expectedMessage = "ProviderOptions.diagnostics.handler must be a function";
    break;
  case "invalid-diagnostics-and-negative-cache":
    options.diagnostics = { handler: null };
    options.negativePathCache = "yes";
    expectedMessage = "ProviderOptions.diagnostics.handler must be a function";
    break;
  default:
    throw new Error(`unknown startup cleanup scenario: ${scenario}`);
}

await assert.rejects(createProvider(options), (error) => {
  assert.equal(error?.code, "invalidArgument");
  assert.equal(error?.message, expectedMessage);
  return true;
});
