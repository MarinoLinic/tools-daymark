(() => {
  if (globalThis.daymarkWatchLoaded) return;
  globalThis.daymarkWatchLoaded = true;
  let id;
  let player;
  let lastPosition;
  let ended = false;
  let restartObserved = false;
  let last;
  let nextRetry;
  let loopObserver;
  let lastSearch;
  let lastWatchPath;
  let urlVideo;

  function activeId() {
    const onWatch = location.pathname === "/watch";
    const search = onWatch ? location.search : "";
    if (lastWatchPath !== onWatch || lastSearch !== search) {
      const value = onWatch ? new URLSearchParams(search).get("v") : null;
      urlVideo = /^[\w-]{11}$/.test(value ?? "") ? value : null;
      lastSearch = search;
      lastWatchPath = onWatch;
    }
    return urlVideo;
  }

  function send(message) {
    if (!document.hidden) void chrome.runtime.sendMessage(message).catch(() => {});
  }

  function reset() {
    id = activeId();
    lastPosition = undefined;
    ended = false;
    restartObserved = false;
    last = undefined;
  }

  function sample(event, refresh = false, retry = false) {
    if (document.hidden) return;
    if (id !== activeId()) reset();
    if (!id) return;
    const container = document.getElementById("movie_player");
    const video = event?.target instanceof HTMLVideoElement ? event.target : container?.querySelector("video");
    if (!container || !(video instanceof HTMLVideoElement) || !container.contains(video) ||
        container.classList.contains("ad-showing")) return;
    if (video !== player) {
      loopObserver?.disconnect();
      loopObserver = new MutationObserver(() => sample());
      loopObserver.observe(video, { attributes: true, attributeFilter: ["loop"] });
      player = video;
      lastPosition = undefined;
      ended = false;
    }
    const duration = Number.isFinite(video.duration) && video.duration > 0 && video.duration <= 604800
      ? Math.max(1, Math.round(video.duration)) : null;
    const position = video.currentTime;
    if (event?.type === "ended") ended = true;
    const nearEnd = duration && lastPosition >= video.duration - 1;
    // A native loop typically suppresses ended. A manual replay after an ended
    // event is also an observed restart. A general seek is not reported.
    if (!video.paused && position < 1.2 && (ended || (video.loop && nearEnd))) {
      restartObserved = true;
      ended = false;
    } else if (ended && position >= 1.2 && !video.ended) {
      ended = false;
    }
    lastPosition = position;
    const signature = [id, video.loop, restartObserved].join(":");
    if (!refresh && !retry && signature === last) return;
    last = signature;
    send({ type: "sample", videoId: id, loopEnabled: video.loop, restartObserved, refresh, retry });
  }

  function refresh() {
    sample(null, true);
    clearTimeout(nextRetry);
    // One retry lets asynchronous player metadata settle after a transition.
    nextRetry = setTimeout(() => sample(null, false, true), 900);
  }

  document.addEventListener("yt-navigate-start", () => {
    clearTimeout(nextRetry);
    if (id) send({ type: "clear", videoId: id });
    id = undefined;
    last = undefined;
  });
  document.addEventListener("yt-navigate-finish", refresh);
  document.addEventListener("visibilitychange", () => {
    if (!document.hidden) refresh();
  });
  for (const event of ["loadedmetadata", "durationchange", "playing", "ended", "timeupdate"]) {
    document.addEventListener(event, e => {
      if (e.target instanceof HTMLVideoElement) sample(e);
    }, true);
  }
  chrome.runtime.onMessage.addListener(message => {
    if (message.type === "refresh") refresh();
  });
  refresh();
})();
