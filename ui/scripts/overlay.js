import { call, on } from "./bridge.js";
import { createOrb } from "./orb.js";
import { createBar } from "./bar.js";
import { createMini } from "./mini.js";
import { loudness } from "./voice.js";

const island = document.getElementById("island");

const LOOKS = {
  starting: "listening",
  recording: "listening",
  transcribing: "working",
  rewriting: "working",
  confirming: "working",
  done: "done",
  failed: "problem",
};

/** Only the selected design is initialized. Bar and Orb reuse this window. */
const make = {
  bar: () => createBar(document.getElementById("bar")),
  orb: () => {
    const orb = createOrb(document.getElementById("orb"));
    const caption = document.getElementById("caption");
    /** `message` wraps and stays centred; the words so far keep their newest end in view. */
    function say(text, message) {
      const line = document.createElement("span");
      line.textContent = text;
      caption.replaceChildren(...(text ? [line] : []));
      caption.classList.toggle("message", message);
      caption.classList.remove("tail");
      caption.classList.toggle("tail", Boolean(text) && !message && line.offsetWidth > caption.clientWidth);
      caption.classList.toggle("shown", Boolean(text));
    }
    return {
      ...orb,
      say: (text) => say(text, true),
      hear: (text) => say(text, false),
      setLevel(level) {
        orb.setLevel(level);
        island.style.setProperty("--level", level.toFixed(3));
      },
      stop() {
        orb.stop();
        say("", false);
      },
    };
  },
  mini: () => createMini(document.getElementById("mini")),
};
const made = {};

let look = null;
let resting;
let demonstration = [];
let activeMode = "";
let modes = [];

function applySettings(config) {
  const { overlay, overlay_design: design } = config.interface;
  island.dataset.edge = overlay;
  island.dataset.design = design;
  document.getElementById("bar").dataset.edge = overlay;
  modes = config.modes;
  activeMode = modes.find((mode) => mode.id === config.active_mode)?.name ?? "";
  const next = (made[design] ??= make[design]());
  if (look !== next) {
    look?.stop();
    look = next;
  }
}

function appear() {
  clearTimeout(resting);
  look.start();
  island.classList.add("here");
}

function leave() {
  endDemonstration();
  island.classList.remove("here");
  // Keep drawing until it is out of sight.
  clearTimeout(resting);
  resting = setTimeout(() => {
    look.stop();
    look.setState("idle");
    look.say("");
    look.hear?.("");
  }, 280);
}

function onStage({ stage, mode, message }) {
  endDemonstration();
  const next = LOOKS[stage];
  if (next) {
    look.setState(next);
    look.setMode?.(mode);
    appear();
  }
  if (message) {
    appear();
    if (stage !== "failed") {
      look.setState("idle");
    }
    look.say(message);
  } else if (next) {
    const showMode = stage === "starting" && island.dataset.design === "orb" &&
      modes.some((item) => item.name === mode && item.kind === "rewrite");
    look.say(showMode ? mode : "");
  }
}

/** The chosen design at work, for the settings. Nobody is listening. */
function demonstrate() {
  endDemonstration();
  const begun = performance.now();
  look.say("");
  look.setState("idle");
  look.setState("listening");
  look.setMode?.(activeMode);
  appear();
  demonstration = [
    setInterval(() => {
      const seconds = (performance.now() - begun) / 1000;
      look.setLevel(loudness(seconds), { seconds });
    }, 33),
    setTimeout(() => {
      clearInterval(demonstration[0]);
      look.setLevel(0);
      look.setState("working");
    }, 2500),
  ];
}

function endDemonstration() {
  const [voice, work] = demonstration;
  clearInterval(voice);
  clearTimeout(work);
  demonstration = [];
}

on("dictation", (update) => {
  if (!look) {
    return;
  }
  switch (update.type) {
    case "stage":
      onStage(update);
      break;
    case "level":
      look.setLevel(update.level, update);
      break;
    case "preview":
      look.hear?.(update.text);
      break;
  }
});
on("note", (text) => {
  endDemonstration();
  look.setState("idle");
  look.say(text);
  appear();
});
on("demonstrate", demonstrate);
on("leave", leave);
on("config", applySettings);

applySettings((await call("snapshot")).config);
await call("overlay_loaded");
