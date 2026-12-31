// First start: choose the models and download them. Nothing is fetched before the
// user says so.

import { call } from "../bridge.js";
import { button, fill, h, megabytes, row, segmented, select, toast, toggle } from "../dom.js";
import { LANGUAGES } from "../languages.js";
import { saveConfig, state, watch } from "../store.js";

export function firstRun(container, head, onReady) {
  const model = (id) => state.models.find((candidate) => candidate.id === id);
  const speechModels = () => state.models.filter((candidate) => candidate.role === "speech" && isAllowed(candidate));
  // Models that only clean up English are offered later, under Models.
  const languageModels = () =>
    state.models.filter((candidate) => candidate.role === "language" && !candidate.cleanup && isAllowed(candidate));
  const isAllowed = (candidate) => !forWork || candidate.commercial_use;

  let forWork = false;
  let showAll = false;
  let speech = state.recommendation.speech_model;
  /** Empty for none. */
  let language = state.recommendation.language_model;
  let speakers = false;
  let spoken = state.config.speech.language;

  const form = h("div", {});
  const foot = h("div", { class: "setup-foot" });
  head({ title: "Get Bolo ready" });
  container.append(
    h(
      "section",
      { class: "setup" },
      h(
        "p",
        { class: "lead" },
        "Bolo runs entirely on this computer. Choose the models it should use. They are downloaded once, and after that everything works without internet.",
      ),
      form,
      foot,
    ),
  );

  const suggestedSpeech = () => (isAllowed(model(state.recommendation.speech_model)) ? state.recommendation.speech_model : "hinglish-apex");
  /** The same model in another precision, such as roman-urdu-turbo-q8. */
  const isVariant = (candidate) => state.models.some((other) => candidate.id.startsWith(`${other.id}-`));

  function option({ group, type = "radio", checked, title, badge, text, facts, onChange }) {
    return h(
      "label",
      { class: "option" },
      h("input", { type, name: group, checked, disabled: Boolean(state.install), onChange }),
      h(
        "span",
        {},
        h("strong", {}, title, badge && h("span", { class: "tag" }, badge)),
        h("span", {}, text),
        facts && h("small", {}, facts),
      ),
    );
  }

  function modelOption(candidate, { group, checked, suggested, onChange }) {
    const tooBig = candidate.memory_mb * 1e6 > state.hardware.memory_total * 0.4;
    return option({
      group,
      checked,
      title: candidate.name,
      badge: candidate.id === suggested ? "Suggested" : tooBig && "Heavy for this computer",
      text: candidate.summary,
      facts: [
        candidate.installed ? "Already here" : megabytes(candidate.bytes),
        `${megabytes(candidate.memory_mb * 1e6)} of memory`,
        candidate.license,
      ].join(" · "),
      onChange,
    });
  }

  function draw() {
    const update = (change) => () => {
      change();
      draw();
    };
    const suggested = suggestedSpeech();
    const all = speechModels();
    const shown = all
      .filter((candidate) => showAll || !isVariant(candidate) || candidate.id === speech)
      .sort((a, b) => (b.id === suggested) - (a.id === suggested));
    const hidden = all.length - shown.length;
    const focused = form.contains(document.activeElement) && document.activeElement.name;
    fill(
      form,
      row(
        "What is it for?",
        forWork
          ? "Only models whose licence allows commercial work are shown."
          : "The best Roman Urdu model may only be used privately.",
        segmented(
          "What is it for?",
          [
            [false, "Personal"],
            [true, "Work"],
          ],
          forWork,
          (value) => {
            forWork = value;
            if (!isAllowed(model(speech)) || !value) {
              speech = suggestedSpeech();
            }
            draw();
          },
        ),
      ),

      h("h2", {}, "Speech"),
      h("p", { class: "quiet" }, "Turns your voice into words."),
      h(
        "div",
        { class: "options" },
        shown.map((candidate) =>
          modelOption(candidate, {
            group: "speech",
            checked: candidate.id === speech,
            suggested,
            onChange: update(() => (speech = candidate.id)),
          }),
        ),
      ),
      hidden > 0 &&
        h(
          "button",
          { type: "button", class: "link more-models", onClick: update(() => (showAll = true)) },
          `Show ${hidden} more in other sizes`,
        ),
      model(speech).takes_language &&
        row(
          "Language you speak",
          "Naming it is more reliable than letting the model find out.",
          select("Language you speak", LANGUAGES, spoken, (value) => (spoken = value)),
        ),

      h("h2", {}, "Fixing and rewriting"),
      h("p", { class: "quiet" }, "Adds punctuation, fixes slips, and writes emails or chat messages from what you say."),
      h(
        "div",
        { class: "options" },
        languageModels().map((candidate) =>
          modelOption(candidate, {
            group: "language",
            checked: candidate.id === language,
            suggested: state.recommendation.language_model,
            onChange: update(() => (language = candidate.id)),
          }),
        ),
        option({
          group: "language",
          checked: !language,
          title: "None",
          text: "You always get your exact words. Faster, and needs the least memory.",
          onChange: update(() => (language = "")),
        }),
      ),

      h("h2", {}, "Meetings"),
      h(
        "div",
        { class: "options" },
        option({
          group: "speakers",
          type: "checkbox",
          checked: speakers,
          title: "Tell people apart",
          text: "Writes who said what in the transcript of a meeting.",
          facts: megabytes(model("speakers").bytes),
          onChange: update(() => (speakers = !speakers)),
        }),
      ),

      h("h2", {}, "Bolo itself"),
      row(
        "Start with Windows",
        "It then waits next to the clock, without a window.",
        toggle("Start with Windows", state.config.interface.start_with_system, (value) =>
          saveConfig((config) => (config.interface.start_with_system = value)).catch(draw),
        ),
      ),
      state.update.supported &&
        row(
          "Look for new versions",
          "Every half hour Bolo asks GitHub and gets a new version ready. You decide whether to install it.",
          toggle("Look for new versions", state.config.updates.automatic, (value) =>
            saveConfig((config) => (config.updates.automatic = value)).catch(draw),
          ),
        ),
    );
    if (focused) {
      // The arrow keys go on from here.
      const inputs = [...form.querySelectorAll(`[name="${focused}"]`)];
      (inputs.find((input) => input.checked) ?? inputs[0])?.focus({ preventScroll: true });
    }
    drawFoot();
  }

  const wanted = () => [speech, language, speakers && "speakers"].filter(Boolean);

  function drawFoot() {
    const running = state.install;
    if (running) {
      const left = (running.all_total - running.all_received) / Math.max(1, running.bytes_per_second);
      fill(
        foot,
        h("progress", { max: running.all_total, value: running.all_received, "aria-label": "Download" }),
        h(
          "p",
          {},
          `${running.name}. ${megabytes(running.all_received)} of ${megabytes(running.all_total)} together`,
          running.bytes_per_second > 0 && `, about ${Math.max(1, Math.ceil(left / 60))} min left`,
        ),
        button("Pause", () => call("cancel_install")),
      );
      return;
    }
    // With the engines they need.
    const size = wanted().reduce((total, id) => total + model(id).missing, 0);
    const free = state.hardware.disk_free;
    const fits = !free || free > size + 5e8;
    fill(
      foot,
      button(size > 0 ? `Download ${megabytes(size)}` : "Start", install, { kind: "primary", disabled: !fits }),
      h(
        "p",
        { class: fits ? "quiet" : "notice" },
        fits
          ? `From Hugging Face and GitHub to ${state.data_folder}`
          : `Only ${megabytes(free)} are free on the drive of ${state.data_folder}. Choose smaller models or make room.`,
      ),
    );
  }

  async function install() {
    try {
      await saveConfig((config) => {
        config.speech.model = speech;
        config.speech.language = spoken;
        config.llm.provider = language ? "built_in" : "off";
        config.llm.model = language;
        config.meetings.detect_speakers = speakers;
      });
      await call("install_models", { ids: wanted() });
    } catch (problem) {
      toast(String(problem), "problem");
    }
  }

  draw();
  const stops = [
    watch("install", () => {
      // Everything stands still while something is on its way.
      const isLocked = Boolean(form.querySelector("input[type=radio]:disabled"));
      if (isLocked === Boolean(state.install)) {
        drawFoot();
      } else {
        draw();
      }
    }),
    // Dictation works as soon as there is speech; the rest follows meanwhile.
    watch("models", () => model(speech).installed && state.config.speech.model === speech && onReady()),
  ];
  return () => stops.forEach((stop) => stop());
}
