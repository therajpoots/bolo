// What is new in the version that runs: after it has installed itself, or when
// the user asks. Bolo carries these notes with it, so they need no internet.

import { call } from "./bridge.js";
import { button, fill, h, iconButton } from "./dom.js";
import { markdown } from "./markdown.js";
import { createMark } from "./mark.js";
import { dress } from "./theme.js";

/** Nobody has to close it after an update; it goes away by itself. */
const READING_MS = 45_000;

const card = document.getElementById("news");
const isInstalled = new URLSearchParams(location.search).has("installed");
const [{ config, version }, everything] = await Promise.all([call("snapshot"), call("release_notes")]);
const notes = everything.find((news) => news.version === version);
const close = () => call("close_news");

fill(
  card,
  h(
    "div",
    { class: "offer-head", "data-tauri-drag-region": true },
    createMark(20),
    h("span", {}, "Bolo"),
    iconButton("close", "Close", close),
  ),
  h(
    "div",
    { class: "offer-text" },
    h("h1", {}, isInstalled ? `Bolo is now version ${version}` : `What is new in Bolo ${version}`),
    h(
      "p",
      {},
      isInstalled
        ? "It installed itself while you were away. Your settings, history and models are as they were."
        : "Older versions are under Settings → About.",
    ),
  ),
  h(
    "section",
    { class: "offer-news", tabIndex: 0, "aria-label": "What is new" },
    markdown(notes?.text || "Nothing is written about this version."),
  ),
  h("div", { class: "offer-foot" }, h("div", { class: "offer-buttons" }, h("span", { class: "link" }), button("OK", close, { kind: "primary" }))),
);

if (isInstalled) {
  const timer = setTimeout(close, READING_MS);
  // Somebody who reads it keeps it.
  for (const event of ["pointerenter", "focusin"]) {
    card.addEventListener(event, () => clearTimeout(timer), { once: true });
  }
}
window.addEventListener("keydown", (event) => {
  if (event.key === "Escape") {
    close();
  }
});

dress(config.interface);
// A hidden page gets no animation frames, so a moment has to do.
setTimeout(() => call("reveal_update"), 90);
