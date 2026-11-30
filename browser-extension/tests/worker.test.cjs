const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const test = require("node:test");
const vm = require("node:vm");

const program = fs.readFileSync(path.join(__dirname, "..", "worker.js"), "utf8");
const browserOrigin = "https://www.youtube.com";
const videoId = "ABCDEFGHIJK";
const tab = { id: 1, windowId: 1, active: true, url: browserOrigin + "/watch?v=" + videoId };
const sender = { frameId: 0, tab, origin: browserOrigin };
const tick = () => new Promise(resolve => setImmediate(resolve));

function event() {
  let fn;
  return { addListener(value) { fn = value; }, fire(...args) { return fn(...args); } };
}

function browser() {
  let allowed = true;
  const observed = [];
  const requests = event();
  const revoked = event();
  const tabs = { get: async () => tab, onActivated: event() };
  const chrome = {
    permissions: { contains: async () => allowed, onAdded: event(), onRemoved: revoked },
    tabs,
    windows: { get: async () => ({ focused: true }), onFocusChanged: event() },
    runtime: {
      onMessage: requests,
      getURL: name => "chrome-extension://fixture/" + name,
      sendNativeMessage: async (_host, payload) => {
        observed.push(payload);
        return { state: "ready" };
      },
    },
    scripting: {
      executeScript: async () => [{ result: { channelId: "UCabcdefghijklmnopqrstuv", channelName: "Synthetic", durationSeconds: 500 } }],
      unregisterContentScripts: async () => {},
    },
  };
  vm.runInNewContext(program, { URL, chrome }, { filename: "worker.js" });
  return {
    tabs,
    video() { return observed.filter(message => message.type === "video"); },
    sample(flags = {}) {
      requests.fire({ type: "sample", videoId, loopEnabled: true, restartObserved: false, ...flags }, sender);
    },
    revoke() {
      allowed = false;
      revoked.fire();
    },
  };
}

test("a late foreground check cannot replace a newer accepted sample", async () => {
  const mock = browser();
  let finishFirst;
  mock.tabs.get = () => {
    mock.tabs.get = async () => tab;
    return new Promise(resolve => { finishFirst = resolve; });
  };
  mock.sample();
  await tick();
  mock.sample({ restartObserved: true });
  await tick();
  finishFirst(tab);
  await tick();
  assert.deepEqual(mock.video().map(message => message.video.restartObserved), [true]);
});

test("revoking access invalidates an in-flight observation", async () => {
  const mock = browser();
  let release;
  mock.tabs.get = () => {
    mock.tabs.get = async () => tab;
    return new Promise(resolve => { release = resolve; });
  };
  mock.sample();
  await tick();
  mock.revoke();
  release(tab);
  await tick();
  mock.sample({ restartObserved: true });
  await tick();
  assert.deepEqual(mock.video(), []);
});

test("a metadata retry skips an unchanged observation already accepted by Daymark", async () => {
  const mock = browser();
  mock.sample({ refresh: true });
  await tick();
  mock.sample({ retry: true });
  await tick();
  assert.equal(mock.video().length, 1);
  mock.sample({ restartObserved: true });
  await tick();
  assert.equal(mock.video().length, 2);
});
