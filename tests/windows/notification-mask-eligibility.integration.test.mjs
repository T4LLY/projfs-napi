import assert from "node:assert/strict";
import { pathToFileURL } from "node:url";
import { test } from "node:test";

const publicEntry = process.env.PROJFS_WINDOWS_TEST_ENTRY;
if (!publicEntry) throw new Error("run Windows integration tests through npm run test:windows");

const entry = pathToFileURL(publicEntry);
const [{ prepareNotificationRegistration }, { loadNativeBinding }] = await Promise.all([
  import(new URL("./notifications.js", entry).href),
  import(new URL("./native.js", entry).href),
]);

const notificationKinds = [
  "FileOpened",
  "NewFileCreated",
  "FileOverwritten",
  "PreDelete",
  "PreRename",
  "PreSetHardlink",
  "FileRenamed",
  "HardlinkCreated",
  "FileHandleClosedNoModification",
  "FileHandleClosedFileModified",
  "FileHandleClosedFileDeleted",
  "FilePreConvertToFull",
];
const supportedKinds = new Set([
  "FileOpened",
  "NewFileCreated",
  "FileOverwritten",
  "FileRenamed",
]);

test("notification mask eligibility counts unsupported masks only after successful conversion", async () => {
  const binding = loadNativeBinding();
  const Original = binding.NativeNotificationHandler;
  const resolutions = [];
  let callback;
  let nextResponse;
  let handlerCalls = 0;

  binding.NativeNotificationHandler = class {
    constructor(nativeCallback) {
      callback = nativeCallback;
    }

    releaseEventLoop() {}
    observationFailureCount() { return 0n; }
    resolveNotification(requestId, response) {
      resolutions.push({ requestId, response });
    }
  };

  let registration;
  try {
    registration = prepareNotificationRegistration({
      handler() {
        handlerCalls += 1;
        return nextResponse;
      },
    });
    assert.ok(registration);
    assert.equal(typeof callback, "function");

    let nextRequestId = 1n;
    async function dispatch(kind, response, expectedNativeResponse, expectedFailureCount) {
      const requestId = nextRequestId++;
      const expectedResolutionCount = resolutions.length + 1;
      const previousHandlerCalls = handlerCalls;
      nextResponse = response;
      callback({
        requestId,
        kind,
        path: "item",
        isDirectory: false,
        triggeringProcessId: 1,
      });

      for (let turn = 0; turn < 20 && resolutions.length < expectedResolutionCount; turn += 1) {
        await new Promise((resolve) => setImmediate(resolve));
      }

      assert.equal(handlerCalls, previousHandlerCalls + 1, `${kind}: handler was not invoked`);
      assert.equal(resolutions.length, expectedResolutionCount, `${kind}: callback did not settle`);
      assert.deepEqual(resolutions.at(-1), { requestId, response: expectedNativeResponse });
      assert.equal(registration.observationFailureCount(), expectedFailureCount, `${kind}: unexpected failure count`);
    }

    let expectedCount = 0n;
    const maskUpdates = [
      {
        name: "replacement",
        publicMask: ["preDelete"],
        nativeResponse: { hresult: 0, maskMode: "Events", notifications: ["PreDelete"] },
      },
      {
        name: "suppression",
        publicMask: "suppress",
        nativeResponse: { hresult: 0, maskMode: "Suppress", notifications: [] },
      },
      {
        name: "existing-mask",
        publicMask: "useExisting",
        nativeResponse: { hresult: 0, maskMode: "UseExisting", notifications: [] },
      },
    ];
    for (const kind of notificationKinds) {
      for (const update of maskUpdates) {
        let getterReads;
        let response;
        if (kind === "PreDelete" && update.name === "replacement") {
          getterReads = 0;
          response = Object.defineProperty({}, "notificationMask", {
            get() {
              getterReads += 1;
              if (getterReads > 1) throw new Error("notificationMask getter was read more than once");
              return update.publicMask;
            },
          });
        } else {
          response = { notificationMask: update.publicMask };
        }
        if (!supportedKinds.has(kind)) expectedCount += 1n;
        await dispatch(kind, response, update.nativeResponse, expectedCount);
        if (getterReads !== undefined) {
          assert.equal(getterReads, 1, "notificationMask getter must be read once during conversion");
        }
      }
    }

    for (const kind of notificationKinds) {
      await dispatch(kind, undefined, { hresult: 0, notifications: [] }, expectedCount);
      await dispatch(
        kind,
        { hresult: -2147467259 },
        { hresult: -2147467259, notifications: [] },
        expectedCount,
      );
    }

    expectedCount += 1n;
    await dispatch(
      "PreDelete",
      { notificationMask: ["invalid-kind"] },
      { hresult: -2147467259, notifications: [] },
      expectedCount,
    );
    assert.equal(expectedCount, 25n, "eight unsupported kinds times three masks plus one shape-invalid response should count");
  } finally {
    registration?.releaseEventLoop();
    binding.NativeNotificationHandler = Original;
  }
});
