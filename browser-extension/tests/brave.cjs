const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const { chromium } = require(process.env.PLAYWRIGHT_MODULE || "playwright");

const source = path.resolve(__dirname, "..");
const output = process.env.DAYMARK_EXTENSION_QA;
assert.ok(output, "Set DAYMARK_EXTENSION_QA to an empty review folder.");
fs.mkdirSync(output, { recursive: true });
const browser = process.env.BRAVE_PATH ||
  "C:\\Program Files\\BraveSoftware\\Brave-Browser\\Application\\brave.exe";
const first = "ABCDEFGHIJK";
const second = "LMNOPQRSTUV";
const channel = "UCabcdefghijklmnopqrstuv";

async function run(extension, profile, callback) {
  const context = await chromium.launchPersistentContext(path.join(output, profile), {
    executablePath: browser,
    headless: true,
    viewport: { width: 344, height: 310 },
    args: ["--disable-extensions-except=" + extension, "--load-extension=" + extension,
      "--no-first-run", "--disable-background-networking"],
  });
  try {
    const worker = context.serviceWorkers()[0] ||
      await context.waitForEvent("serviceworker", { timeout: 10000 });
    assert.equal(new URL(worker.url()).host, "jhlhnhfibcfakgbnhpmfpaabnofkliki");
    return await callback(context, worker);
  } finally {
    await context.close();
  }
}

async function popup(context, worker, expected, name, theme = "light") {
  const page = await context.newPage();
  await page.emulateMedia({ colorScheme: theme, reducedMotion: "reduce" });
  await page.goto(new URL("/popup.html", worker.url()).href);
  try {
    await page.getByRole("status").getByText(expected, { exact: true }).waitFor({ timeout: 10000 });
  } catch (error) {
    await page.locator("main").screenshot({ path: path.join(output, "popup-check-failed.png") });
    const diagnostic = await worker.evaluate(async () => {
      try {
        return await chrome.runtime.sendNativeMessage("com.marin.daymark_youtube", { type: "status" });
      } catch (failure) {
        return failure.message;
      }
    });
    throw new Error("Popup status: " + await page.getByRole("status").textContent() +
      ". Native bridge: " + JSON.stringify(diagnostic), { cause: error });
  }
  await page.locator("main").screenshot({ path: path.join(output, name), animations: "disabled" });
  await page.close();
}

function html(id) {
  return '<!doctype html><div id="movie_player"><video></video></div><script>' +
    'const state = {position: 0, paused: false, ended: false, length: 500};' +
    'let details = {videoId: ' + JSON.stringify(id) + ', channelId: ' +
    JSON.stringify(channel) + ', author: "Fictional Piano Studio", lengthSeconds: "500"};' +
    'const container = document.getElementById("movie_player");' +
    'container.getPlayerResponse = () => ({videoDetails: details});' +
    'const video = document.querySelector("video");' +
    'for(const [prop, key] of Object.entries({currentTime:"position",duration:"length",paused:"paused",ended:"ended"}))' +
    'Object.defineProperty(video, prop, {get: () => state[key]});' +
    'window.drive = (changes,event) => { Object.assign(state,changes); video.dispatchEvent(new Event(event)); };' +
    'window.changeVideo = (id, stateReady) => {' +
    'document.dispatchEvent(new Event("yt-navigate-start"));' +
    'history.pushState(null,"","/watch?v=" + id);' +
    'if (stateReady) details = {...details, videoId:id, author:"Fictional Second Channel"};' +
    'document.dispatchEvent(new Event("yt-navigate-finish")); };' +
    'window.setLoop = value => { video.loop = value; };' +
    '</script>';
}

async function expectMessage(worker, id, flags = {}) {
  for (let attempt = 0; attempt < 70; attempt++) {
    const value = await worker.evaluate(() => globalThis.messages);
    const found = value.findLast(message => message.type === "video" && message.videoId === id &&
      Object.entries(flags).every(([key, val]) => message.video[key] === val));
    if (found) return found;
    await new Promise(resolve => setTimeout(resolve, 50));
  }
  throw new Error("No matching video metadata reached the native messaging boundary.");
}

(async () => {
  await run(source, "original-profile", (context, worker) =>
    popup(context, worker, "YouTube access is off", "brave-access-off.png"));

  // Use a temporary copy with a granted host to avoid automating a permission
  // prompt on the desktop. The extension source and signed-in profile stay intact.
  const granted = path.join(output, "granted-extension");
  fs.mkdirSync(granted, { recursive: true });
  for (const entry of ["icons", "watch.js", "worker.js", "popup.html", "popup.css", "popup.js"]) {
    fs.cpSync(path.join(source, entry), path.join(granted, entry), { recursive: true });
  }
  const manifest = JSON.parse(fs.readFileSync(path.join(source, "manifest.json"), "utf8"));
  manifest.host_permissions = manifest.optional_host_permissions;
  delete manifest.optional_host_permissions;
  fs.writeFileSync(path.join(granted, "manifest.json"), JSON.stringify(manifest));
  await run(granted, "granted-profile", async (context, worker) => {
    if (process.env.DAYMARK_BRIDGE_INSTALLED === "1") {
      await popup(context, worker, "Enable YouTube details in Daymark Settings", "brave-native-disabled.png");
    }
    await worker.evaluate(async () => {
      globalThis.messages = [];
      chrome.runtime.sendNativeMessage = async (_host, message) => {
        globalThis.messages.push(structuredClone(message));
        return { state: "ready" };
      };
      await chrome.scripting.registerContentScripts([{
        id: "daymark-youtube", matches: ["https://www.youtube.com/*"], js: ["watch.js"],
      }]);
    });
    await popup(context, worker, "Daymark is ready", "brave-bridge-ready-fixture.png", "dark");
    await context.route("https://www.youtube.com/**", route => {
      const request = new URL(route.request().url());
      return route.fulfill({ contentType: "text/html", body: html(request.searchParams.get("v")) });
    });
    const page = await context.newPage();
    await page.bringToFront();
    await page.goto("https://www.youtube.com/watch?v=" + first);
    const observation = await expectMessage(worker, first, { durationSeconds: 500 });
    await page.waitForTimeout(1100);
    assert.equal((await worker.evaluate(() => globalThis.messages)).filter(
      message => message.type === "video" && message.videoId === first).length, 1,
      "The metadata fallback should not start a second native transfer after a good sample.");
    assert.deepEqual(Object.keys(observation.video).sort(), [
      "channelId", "channelName", "durationSeconds", "loopEnabled", "restartObserved",
    ]);
    await page.evaluate(() => window.setLoop(true));
    await expectMessage(worker, first, { loopEnabled: true, restartObserved: false });
    await worker.evaluate(async () => {
      const [tab] = await chrome.tabs.query({ active: true, lastFocusedWindow: true });
      await chrome.scripting.executeScript({
        target: { tabId: tab.id },
        func: () => {
          // Media properties stubbed in MAIN are invisible to the extension's
          // isolated world. Drive the real content script in its own world.
          const video = document.querySelector("video");
          let position = 499.5;
          Object.defineProperties(video, {
            duration: { get: () => 500 },
            currentTime: { get: () => position },
            paused: { get: () => false },
          });
          video.dispatchEvent(new Event("timeupdate"));
          position = 0.3;
          video.dispatchEvent(new Event("timeupdate"));
        },
      });
    });
    await expectMessage(worker, first, { loopEnabled: true, restartObserved: true });
    await page.evaluate(id => window.changeVideo(id, false), second);
    await page.waitForTimeout(1300);
    assert.ok(!(await worker.evaluate(() => globalThis.messages)).some(
      message => message.type === "video" && message.videoId === second));
    await page.evaluate(id => {
      window.setLoop(false);
      window.changeVideo(id, true);
    }, second);
    await expectMessage(worker, second, { channelName: "Fictional Second Channel", restartObserved: false });
    const background = await context.newPage();
    await background.bringToFront();
    await page.evaluate(() => window.setLoop(true));
    await page.waitForTimeout(500);
    assert.ok(!(await worker.evaluate(() => globalThis.messages)).some(
      message => message.type === "video" && message.videoId === second && message.video.loopEnabled));
    await background.close();
  });
  console.log("Brave extension verified with two synthetic watch pages and loop/restart events.");
})().catch(error => { console.error(error); process.exitCode = 1; });
