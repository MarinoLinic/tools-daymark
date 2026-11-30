const host = "com.marin.daymark_youtube";
const origin = "https://www.youtube.com";
const scope = { origins: [origin + "/*"] };
const scriptId = "daymark-youtube";
let permission = chrome.permissions.contains(scope);

function videoId(url) {
  try {
    const page = new URL(url);
    const id = page.searchParams.get("v");
    return page.origin === origin && page.pathname === "/watch" &&
      /^[\w-]{11}$/.test(id ?? "") ? id : null;
  } catch {
    return null;
  }
}

async function send(message) {
  try {
    return await chrome.runtime.sendNativeMessage(host, message);
  } catch {
    return { state: "unavailable" };
  }
}

async function activeSender(sender, id) {
  if (sender.frameId !== 0 || !sender.tab || sender.tab.incognito ||
      sender.origin !== origin || !(await permission)) return false;
  const tab = await chrome.tabs.get(sender.tab.id);
  const window = await chrome.windows.get(tab.windowId);
  return tab.active && !tab.incognito && window.focused && videoId(tab.url) === id;
}

// Read an uploader and video ID from the same player response. The address
// from the extension API is checked again before any observation is sent.
function readUploader(expectedId) {
  const player = document.getElementById("movie_player");
  const responses = [player?.getPlayerResponse?.(), globalThis.ytInitialPlayerResponse];
  for (const response of responses) {
    const details = response?.videoDetails;
    if (details?.videoId === expectedId && /^UC[\w-]{22}$/.test(details.channelId ?? "") &&
        typeof details.author === "string" && details.author.trim()) {
      const seconds = Number(details.lengthSeconds);
      return {
        channelId: details.channelId,
        channelName: details.author.trim().slice(0, 120),
        durationSeconds: !details.isLiveContent && Number.isInteger(seconds) &&
          seconds >= 1 && seconds <= 604800 ? seconds : null,
      };
    }
  }
  return null;
}

let sequence = 0;
let arrival = 0;
let latestAccepted = 0;
let activeScope = 0;
let busy = false;
let pending;
let lastSent;
let uploader;
let clearPending = false;

async function drain() {
  if (busy) return;
  busy = true;
  try {
    while (pending || clearPending) {
      if (clearPending) {
        clearPending = false;
        await send({ type: "clear" });
        continue;
      }
      const { message, sender, generation } = pending;
      pending = undefined;
      if (!(await activeSender(sender, message.videoId)) || generation !== sequence) continue;
      if (message.type === "clear") {
        lastSent = undefined;
        uploader = undefined;
        await send({ type: "clear" });
        continue;
      }
      const key = sender.tab.id + ":" + message.videoId;
      if (uploader?.key !== key || (message.retry && uploader.durationSeconds === null)) {
        const status = await send({ type: "status" });
        if (status.state !== "ready" || generation !== sequence) continue;
        const [{ result }] = await chrome.scripting.executeScript({
          target: { tabId: sender.tab.id, frameIds: [0] },
          world: "MAIN",
          func: readUploader,
          args: [message.videoId],
        });
        if (!result || generation !== sequence) continue;
        uploader = { key, ...result };
      }
      const observation = {
        type: "video",
        videoId: message.videoId,
        video: {
          channelId: uploader.channelId,
          channelName: uploader.channelName,
          durationSeconds: uploader.durationSeconds,
          loopEnabled: message.loopEnabled,
          restartObserved: message.restartObserved,
        },
      };
      const signature = JSON.stringify(observation);
      if (signature === lastSent && !message.refresh) continue;
      if (!(await activeSender(sender, message.videoId)) || generation !== sequence) continue;
      const reply = await send(observation);
      if (generation === sequence) lastSent = reply.state === "ready" ? signature : undefined;
    }
  } catch {
    // The tab can close or navigate during a browser API call.
    lastSent = undefined;
  } finally {
    busy = false;
    if (pending || clearPending) void drain();
  }
}

async function refreshActive() {
  if (!(await permission)) return;
  const [tab] = await chrome.tabs.query({ active: true, lastFocusedWindow: true });
  if (tab && videoId(tab.url)) {
    try {
      await chrome.tabs.sendMessage(tab.id, { type: "refresh" });
    } catch {
      await chrome.scripting.executeScript({ target: { tabId: tab.id }, files: ["watch.js"] });
    }
  } else if (lastSent) {
    clearActive();
  }
}

function clearActive() {
  sequence += 1;
  activeScope += 1;
  pending = undefined;
  if (!lastSent && !uploader) return;
  lastSent = undefined;
  uploader = undefined;
  clearPending = true;
  void drain();
}

chrome.tabs.onActivated.addListener(() => {
  clearActive();
  void refreshActive().catch(() => {});
});
chrome.windows.onFocusChanged.addListener(id => {
  clearActive();
  if (id !== chrome.windows.WINDOW_ID_NONE) void refreshActive().catch(() => {});
});
chrome.permissions.onAdded.addListener(() => {
  permission = chrome.permissions.contains(scope);
});
chrome.permissions.onRemoved.addListener(() => {
  permission = chrome.permissions.contains(scope);
  clearActive();
  void chrome.scripting.unregisterContentScripts({ ids: [scriptId] }).catch(() => {});
});

chrome.runtime.onMessage.addListener((message, sender, respond) => {
  if (sender.url === chrome.runtime.getURL("popup.html")) {
    (async () => {
      if (!["status", "enable", "refresh"].includes(message.type)) return respond({ state: "unavailable" });
      permission = chrome.permissions.contains(scope);
      if (!(await permission)) return respond({ state: "off" });
      if (message.type === "enable") {
        const existing = await chrome.scripting.getRegisteredContentScripts({ ids: [scriptId] });
        if (!existing.length) {
          await chrome.scripting.registerContentScripts([{
            id: scriptId, matches: scope.origins, js: ["watch.js"], runAt: "document_idle",
          }]);
        }
      }
      const status = await send({ type: "status" });
      if (message.type !== "status" && status.state === "ready") await refreshActive();
      respond(status);
    })().catch(() => respond({ state: "unavailable" }));
    return true;
  }
  if (!sender.tab || sender.frameId !== 0 || !message.videoId ||
      sender.origin !== origin) return false;
  if (message.type !== "clear" && !(message.type === "sample" &&
      typeof message.loopEnabled === "boolean" && typeof message.restartObserved === "boolean")) {
    return false;
  }
  // A late active-tab check cannot replace a newer accepted sample or cross
  // a focus / permission boundary.
  const candidate = ++arrival;
  const scopeAtArrival = activeScope;
  activeSender(sender, message.videoId).then(active => {
    if (!active || scopeAtArrival !== activeScope || candidate <= latestAccepted) return;
    latestAccepted = candidate;
    pending = { message, sender, generation: ++sequence };
    void drain();
  }).catch(() => {});
  return false;
});
