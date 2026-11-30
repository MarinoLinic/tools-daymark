const scope = { origins: ["https://www.youtube.com/*"] };
const access = document.querySelector("#access");
const check = document.querySelector("#check");
const state = document.querySelector("#state");
const details = document.querySelector("#details");
let granted = false;
let working = false;

const states = {
  off: ["YouTube access is off", "Allow access to add the channel, video length, and repeat details to Daymark."],
  ready: ["Daymark is ready", "Details stay on this PC. Private windows are excluded."],
  disabled: ["Enable YouTube details in Daymark Settings", "Turn on browser domain reading, then enable YouTube video details in Daymark."],
  unavailable: ["Daymark bridge unavailable", "Install Daymark and run the bridge setup. Then check the connection again."],
};

function show(id) {
  state.dataset.connection = id;
  [state.textContent, details.textContent] = states[id];
}

// Keep the focused button in place while asynchronous access and connection
// checks run. Suppress repeated clicks without moving focus into the popup.
async function update(action = "status") {
  if (working || (action === "refresh" && !granted)) return;
  working = true;
  access.setAttribute("aria-disabled", "true");
  check.setAttribute("aria-disabled", "true");
  try {
    let type = action;
    if (action === "toggle") {
      if (granted) {
        await chrome.permissions.remove(scope);
        type = "status";
      } else {
        type = await chrome.permissions.request(scope) ? "enable" : "status";
      }
    }
    granted = await chrome.permissions.contains(scope);
    if (!granted) {
      show("off");
      return;
    }
    const reply = await chrome.runtime.sendMessage({ type });
    show(Object.hasOwn(states, reply?.state) ? reply.state : "unavailable");
  } catch {
    show("unavailable");
    if (action === "toggle") {
      state.textContent = "Could not change YouTube access";
      details.textContent = "Check your browser’s extension permissions and try again.";
    }
  } finally {
    working = false;
    access.disabled = false;
    check.disabled = !granted;
    access.removeAttribute("aria-disabled");
    check.removeAttribute("aria-disabled");
    access.textContent = granted ? "Remove YouTube access" : "Allow YouTube access";
    access.classList.toggle("primary", !granted);
    check.classList.toggle("primary", granted);
  }
}

access.addEventListener("click", () => update("toggle"));
check.addEventListener("click", () => update("refresh"));
void update();
