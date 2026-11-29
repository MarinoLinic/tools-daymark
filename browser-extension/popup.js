const scope = { origins: ["https://www.youtube.com/*"] };
const access = document.querySelector("#access");
const check = document.querySelector("#check");
const state = document.querySelector("#state");
const details = document.querySelector("#details");
let granted = false;

async function update(type = "status") {
  access.disabled = true;
  check.disabled = true;
  try {
    granted = await chrome.permissions.contains(scope);
    access.textContent = granted ? "Remove YouTube access" : "Allow YouTube access";
    if (!granted) {
      state.dataset.connection = "off";
      state.textContent = "YouTube access is off";
      details.textContent = "Allow access to add channel, video length, and repeat details to Daymark.";
      return;
    }
    const reply = await chrome.runtime.sendMessage({ type });
    state.dataset.connection = reply?.state ?? "unavailable";
    state.textContent = {
      ready: "Daymark is ready",
      disabled: "Enable YouTube details in Daymark Settings",
      unavailable: "Daymark bridge unavailable",
    }[reply?.state] ?? "Daymark bridge unavailable";
    details.textContent = {
      ready: "Details stay on this PC. Brave private windows are excluded.",
      disabled: "Turn on browser domain reading, then enable YouTube video details in Daymark.",
      unavailable: "Install Daymark and run the bridge setup. Then check the connection again.",
    }[reply?.state] ?? "Use the setup guide to connect to Daymark.";
  } catch {
    state.dataset.connection = "unavailable";
    state.textContent = "Daymark bridge unavailable";
  } finally {
    access.disabled = false;
    check.disabled = !granted;
  }
}

access.addEventListener("click", async () => {
  access.disabled = true;
  check.disabled = true;
  try {
    if (granted) {
      await chrome.permissions.remove(scope);
      await update();
    } else {
      const allowed = await chrome.permissions.request(scope);
      await update(allowed ? "enable" : "status");
    }
  } catch {
    state.dataset.connection = "unavailable";
    state.textContent = "Could not change YouTube access";
    access.disabled = false;
    check.disabled = !granted;
  }
});
check.addEventListener("click", () => update("refresh"));
void update();
