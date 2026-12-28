import { call } from "../bridge.js";
import { button, clock, fill, h, icon, length, megabytes, openMenu, program } from "../dom.js";
import { copy, entryList, exportButton } from "../entries.js";
import { shortcutButton } from "../shortcut.js";
import { restartAsAdministrator, saveConfig, state, watch } from "../store.js";
import { createWave } from "../wave.js";
import { firstRun } from "./setup.js";

const BUSY = ["starting", "recording", "transcribing", "rewriting"];
const RECENT = 12;
/** Less is not worth mentioning. */
const NOTICEABLE_DB = 3;

export function render(container, { open, head }) {
  const needsSetup = !state.models.some((model) => model.role === "speech" && model.installed);
  if (needsSetup && !state.config.speech.model.includes(".")) {
    return firstRun(container, head, () => open("dictate"));
  }
  head({ title: "Dictate" });

  const title = h("h2", {});
  const text = h("p", { dir: "auto" });
  const seconds = h("time", {});
  const start = button("", () => call("toggle_dictation"), { kind: "primary" });
  const canvas = h("canvas", { "aria-hidden": "true" });
  const slots = h("div", { class: "slots" });
  const panel = h(
    "section",
    { class: "recorder" },
    h("div", { class: "recorder-head" }, h("div", { class: "recorder-text" }, title, text), seconds, start),
    canvas,
    slots,
  );
  const hints = h("div", { class: "hints" });
  const arriving = h("p", {});
  const sum = h("p", { class: "facts" });
  const latest = h("section", { class: "latest", hidden: true, "aria-label": "Latest dictation" });
  const recent = entryList({ open, from: "dictate" });
  container.append(
    panel,
    hints,
    latest,
    h("section", { class: "recent" }, recent.element, h("div", { class: "recent-foot" }, sum)),
  );

  const wave = createWave(canvas);
  const boostText = h("strong", {});
  let microphones = [];

  function drawStage() {
    const { stage, message, hands_free: handsFree } = state.dictation;
    const isLive = stage === "recording" || stage === "starting";
    const holds = state.config.hotkeys.behavior !== "toggle";
    panel.dataset.stage = stage;
    fill(start, isLive ? [icon("stop", 14), "Stop"] : [h("span", { class: "dot" }), "Record"]);
    start.disabled = stage === "transcribing" || stage === "rewriting";
    if (stage === "recording") {
      wave.listen();
    } else if (stage === "transcribing" || stage === "rewriting") {
      wave.work();
    } else {
      wave.rest();
    }
    switch (stage) {
      case "starting":
        seconds.textContent = "";
        fill(title, "Opening the microphone");
        text.textContent = "";
        break;
      case "recording":
        fill(title, "Listening");
        text.textContent = state.preview || (handsFree ? "Press the key again when you are done." : "Let go when you are done.");
        break;
      case "transcribing":
        fill(title, "Writing it down");
        text.textContent = message || state.preview;
        break;
      case "rewriting":
        // The assistant does something else, and says what.
        fill(title, state.dictation.mode === "Assistant" ? "Working on it" : `Rewriting: ${state.dictation.mode}`);
        text.textContent = message || state.preview;
        break;
      case "confirming":
        fill(title, "Shall I do this?");
        text.textContent = message;
        break;
      case "failed":
        fill(title, "That did not work");
        text.textContent = message;
        break;
      default:
        seconds.textContent = "";
        fill(title, holds ? "Hold" : "Press", shortcutButton("dictate"), "and speak");
        text.textContent = (stage === "dismissed" && message) || "The text appears at your cursor, in any app.";
    }
  }

  function slot(label, value, onClick, hasMenu = true) {
    return h(
      "button",
      { type: "button", class: "slot", "aria-haspopup": hasMenu ? "menu" : undefined, onClick: (event) => onClick(event.currentTarget) },
      h("span", {}, label),
      value,
      hasMenu && icon("down", 14),
    );
  }

  function chooseMode(anchor) {
    const { modes, active_mode: active } = state.config;
    openMenu(
      anchor,
      [
        ...modes.map((mode) => ({
          label: mode.name,
          title: mode.description,
          chosen: mode.id === active,
          action: () => saveConfig((config) => (config.active_mode = mode.id)).catch(() => {}),
        })),
        null,
        { label: "Edit modes", chosen: false, action: () => open("modes") },
      ],
      { label: "Mode" },
    );
  }

  function chooseMicrophone(anchor) {
    const { microphone } = state.config.audio;
    const standard = microphones.find((device) => device.is_default);
    const choose = (id) => () => saveConfig((config) => (config.audio.microphone = id)).catch(() => {});
    openMenu(
      anchor,
      [
        { label: "System default", detail: standard?.name, chosen: !microphone, action: choose(null) },
        ...microphones.map((device) => ({ label: device.name, chosen: device.id === microphone, action: choose(device.id) })),
        null,
        { label: "Test the microphone", chosen: false, action: () => open("settings", "microphone") },
      ],
      { label: "Microphone" },
    );
  }

  function drawSlots() {
    const { modes, active_mode: active, audio } = state.config;
    const device = microphones.find((other) => (audio.microphone ? other.id === audio.microphone : other.is_default));
    fill(
      slots,
      slot("Mode", h("strong", {}, modes.find((mode) => mode.id === active)?.name ?? ""), chooseMode),
      slot("Microphone", h("strong", {}, device?.name ?? "System default"), chooseMicrophone),
      slot("Boost", boostText, () => open("settings", "microphone"), false),
    );
    drawBoost();
  }

  function drawBoost() {
    const { boost } = state;
    const isBoosted = state.dictation.stage === "recording" && state.config.audio.boost && boost >= NOTICEABLE_DB;
    boostText.classList.toggle("boosted", isBoosted);
    boostText.textContent = !state.config.audio.boost ? "Off" : isBoosted ? `+${Math.round(boost)} dB` : "Auto";
  }

  function drawArriving() {
    const download = state.install;
    if (!download) {
      return;
    }
    const isLanguage = state.models.some((model) => model.id === download.wanted && model.role === "language");
    arriving.textContent = `Still downloading ${download.name}, ${megabytes(download.received)} of ${megabytes(download.total)}. ${
      isLanguage ? "Until it is there, you get your exact words." : ""
    }`;
  }

  /** Why something does not work, or not as fast as usual. */
  function drawHints() {
    const blocked = state.out_of_reach;
    drawArriving();
    fill(
      hints,
      state.install && arriving,
      blocked &&
        h(
          "p",
          {},
          `The key does nothing while ${blocked} is in front, because ${blocked} runs as administrator. `,
          h("button", { type: "button", class: "link", onClick: restartAsAdministrator }, "Restart Bolo as administrator"),
        ),
      state.speech.notice && h("p", {}, state.speech.notice),
    );
  }

  function drawLatest(entry, raw = false) {
    latest.hidden = !entry;
    if (!entry) {
      fill(latest);
      return;
    }
    const text = raw ? entry.raw_text : entry.final_text;
    const differs = entry.raw_text.trim() !== entry.final_text.trim();
    const saved = entry.id > 0 && state.config.history.enabled;
    fill(
      latest,
      h(
        "div",
        { class: "latest-head" },
        h("h2", {}, "Latest"),
        h("span", { class: "facts" }, [entry.mode, program(entry.app), !saved && "Not saved"].filter(Boolean).join(" · ")),
        differs && button(raw ? "Show result" : "Show original", () => drawLatest(entry, !raw)),
        saved && exportButton(entry.id),
        button("Copy", () => copy(text), { symbol: "copy" }),
      ),
      entry.notice && h("p", { class: "notice" }, entry.notice),
      h("p", { class: "reading", dir: "auto" }, text),
    );
  }

  let request = 0;
  async function drawRecent() {
    const mine = ++request;
    drawLatest(state.last);
    const [entries, statistics] = await Promise.all([
      call("list_history", { search: "", kind: "dictation", limit: RECENT, offset: 0 }),
      call("statistics"),
    ]);
    if (request !== mine) {
      return;
    }
    recent.clear();
    recent.add(entries.filter((entry) => entry.id !== state.last?.id));
    if (!entries.length && state.last) {
      fill(sum);
      return;
    }
    if (entries.length === 0) {
      recent.element.append(
        h("div", { class: "empty" }, h("h2", {}, "Nothing dictated yet"), h("p", {}, "Click into any text field, hold the key and say something.")),
      );
      fill(sum);
      return;
    }
    // Most people type about 40 words a minute.
    const saved = Math.max(0, (statistics.words / 40) * 60_000 - statistics.spoken_ms);
    fill(
      sum,
      [
        `${statistics.words.toLocaleString()} words so far`,
        saved > 60_000 && `about ${length(saved)} faster than typing`,
        statistics.median_wait_ms > 0 && `usually ready in ${(statistics.median_wait_ms / 1000).toFixed(1)} s`,
      ]
        .filter(Boolean)
        .join(" · "),
    );
  }

  drawStage();
  drawSlots();
  drawHints();
  drawRecent();
  call("microphones")
    .then((found) => {
      microphones = found;
      drawSlots();
    })
    .catch(() => {});

  const stops = [
    watch("dictation", () => {
      drawStage();
      drawBoost();
    }),
    watch("preview", () => BUSY.includes(state.dictation.stage) && (text.textContent = state.preview)),
    watch("level", ({ level, seconds: spoken }) => {
      wave.push(level);
      seconds.textContent = clock(spoken * 1000);
      drawBoost();
    }),
    watch("out-of-reach", drawHints),
    // Several times a second, so the buttons next to it stay where they are.
    watch("install", () => (Boolean(state.install) === hints.contains(arriving) ? drawArriving() : drawHints())),
    watch("status", drawHints),
    watch("config", () => {
      drawSlots();
      drawStage();
    }),
    watch("history", drawRecent),
  ];
  return () => {
    request += 1;
    if (!state.config.history.enabled) {
      state.last = null;
    }
    wave.stop();
    stops.forEach((stop) => stop());
  };
}
