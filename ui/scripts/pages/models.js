// The models, as a page of the settings.

import { call } from "../bridge.js";
import { button, confirmAction, fill, h, iconButton, megabytes, toast } from "../dom.js";
import { saveConfig, state, watch } from "../store.js";

const GROUPS = [
  ["Speech", "Turns your voice into words. One is used at a time.", (model) => model.role === "speech"],
  ["Language", "Fixes and rewrites the words. Optional.", (model) => model.role === "language" && !model.cleanup],
  [
    "Cleanup only",
    "Made for one job: tidying up English dictation, with your own corrections applied. Small and quick, but Roman Urdu only gets punctuation, nothing is translated or written anew, and the assistant and meeting notes need a model from above.",
    (model) => model.role === "language" && Boolean(model.cleanup),
  ],
  ["Voices", "Tells people in a meeting apart. Optional.", (model) => model.role === "speakers"],
];

export function renderModels(container) {
  function inUse(model) {
    if (model.role === "speech") {
      return state.speech.model === model.name || state.config.speech.model === model.id;
    }
    if (model.role === "language") {
      return state.config.llm.provider === "built_in" && (state.language.model === model.name || state.config.llm.model === model.id);
    }
    return state.config.meetings.detect_speakers;
  }

  async function use(model) {
    await saveConfig((config) => {
      if (model.role === "speech") {
        config.speech.model = model.id;
      } else if (model.role === "language") {
        config.llm.provider = "built_in";
        config.llm.model = model.id;
      } else {
        config.meetings.detect_speakers = true;
      }
    }).catch(() => {});
    draw();
  }

  async function remove(model) {
    if (await confirmAction(`Delete ${model.name}? You can download it again later (${megabytes(model.bytes)}).`, "Delete")) {
      try {
        await call("remove_model", { id: model.id });
      } catch (problem) {
        toast(String(problem), "problem");
      }
      state.models = await call("models");
      draw();
    }
  }

  function actions(model) {
    const install = state.install;
    if (install?.wanted === model.id) {
      return [
        h("progress", { max: install.total, value: install.received, "aria-label": `Downloading ${model.name}` }),
        button("Pause", () => call("cancel_install")),
      ];
    }
    if (!model.installed) {
      return button(
        `Download ${megabytes(model.missing)}`,
        () => call("install_models", { ids: [model.id] }).catch((problem) => toast(String(problem), "problem")),
        { disabled: Boolean(install) },
      );
    }
    return [
      inUse(model) ? h("span", { class: "in-use" }, "In use") : button("Use", () => use(model)),
      iconButton("trash", `Delete ${model.name}`, () => remove(model)),
    ];
  }

  function draw() {
    fill(
      container,
      GROUPS.map(([title, text, belongs]) => [
        h("h2", { class: "group" }, title),
        h("p", { class: "quiet" }, text),
        h(
          "section",
          { class: "rows" },
          state.models
            .filter(belongs)
            // What is here already comes first.
            .sort((a, b) => b.installed - a.installed)
            .map((model) =>
              h(
                "article",
                { class: "row model" },
                h(
                  "div",
                  { class: "row-text" },
                  h("h3", {}, model.name, model.recommended && h("span", { class: "tag" }, "Suggested")),
                  h("p", {}, model.summary),
                  h("p", { class: "facts" }, [megabytes(model.bytes), `${megabytes(model.memory_mb * 1e6)} of memory`, model.license].join(" · ")),
                ),
                h("div", { class: "row-control" }, actions(model)),
              ),
            ),
        ),
      ]),
      h(
        "p",
        { class: "facts foot" },
        "Models come from Hugging Face and are checked against their published checksums. Bolo uses the internet only for them and to look for new versions of itself.",
      ),
    );
  }

  draw();
  const stops = ["models", "install", "status"].map((topic) => watch(topic, draw));
  return () => stops.forEach((stop) => stop());
}
