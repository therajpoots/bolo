import { call } from "../bridge.js";
import { designChoice } from "../designs.js";
import { button, confirmAction, fill, h, megabytes, row, segmented, select, toast, toggle, when } from "../dom.js";
import { LANGUAGES } from "../languages.js";
import { markdown } from "../markdown.js";
import { createMeter } from "../meter.js";
import { shortcutButton } from "../shortcut.js";
import { restartAsAdministrator, saveConfig, state, watch } from "../store.js";
import { renderModels } from "./models.js";

export const SECTIONS = [
  ["general", "General"],
  ["shortcuts", "Shortcuts"],
  ["assistant", "Assistant"],
  ["microphone", "Microphone"],
  ["speech", "Speech"],
  ["rewriting", "Rewriting"],
  ["models", "Models"],
  ["inserting", "Inserting text"],
  ["meetings", "Meetings"],
  ["privacy", "Privacy"],
  ["about", "About"],
];

const DEVICES = [
  ["auto", "Whatever is fastest"],
  ["gpu", "Graphics card"],
  ["cpu", "Processor"],
];
const IDLE = [
  [0, "Never"],
  [5, "After 5 minutes"],
  [20, "After 20 minutes"],
  [60, "After an hour"],
];

export function render(container, { open, detail, head }) {
  const section = SECTIONS.some(([id]) => id === detail) ? detail : "general";
  head({ title: SECTIONS.find(([id]) => id === section)[1] });
  return PAGES[section](container, open);
}

/** Change one setting by its path, such as `speech.device`. */
const set = (path) => (value) => {
  const names = path.split(".");
  const last = names.pop();
  return saveConfig((config) => {
    names.reduce((object, name) => object[name], config)[last] = value;
  });
};

const rows = (...content) => h("section", { class: "rows" }, content);
const part = (title, ...content) => [h("h2", { class: "group" }, title), rows(...content)];

/** A page that draws itself anew after changes. `content` gets the settings, and
    two ways to change them: with and without a new picture. */
function page(content, topics = []) {
  return (container, open) => {
    let leave = null;
    let disposed = false;
    const quietly = (path) => (value) => set(path)(value).catch(draw);
    const redraw = (path) => (value) => set(path)(value).then(draw, draw);
    function draw() {
      if (disposed) {
        return;
      }
      leave?.();
      leave = null;
      fill(container, content(state.config, { quietly, redraw, draw, open, onLeave: (action) => (leave = action) }));
    }
    draw();
    const stops = topics.map((topic) =>
      watch(topic, () => {
        // Redrawing would interrupt someone who is choosing or typing.
        if (!container.contains(document.activeElement) || document.activeElement === container) {
          draw();
        }
      }),
    );
    return () => {
      disposed = true;
      leave?.();
      stops.forEach((stop) => stop());
    };
  };
}

/** A plan of the assistant, as the program describes it. */
function planView({ summary, steps, answer, refusal, asks, doubts }) {
  if (steps.length === 0) {
    return h("p", { class: answer ? "" : "notice" }, answer ?? refusal);
  }
  const texts = steps.filter((step) => step.action === "write").map((step) => step.text);
  return [
    h("p", {}, h("strong", {}, summary)),
    texts.map((text) => h("pre", { class: "reading", dir: "auto" }, text)),
    doubts.length > 0 && h("p", { class: "notice" }, doubts.join(" ")),
    h("p", { class: "facts" }, asks ? "Bolo would show this and wait for the key." : "Bolo would do this right away."),
  ];
}

const PAGES = {
  general: page((config, { quietly, draw }) => {
    const look = config.interface;
    const words = row(
      "Show words while speaking",
      "In the bar or below the orb, as soon as they are understood.",
      toggle("Show words while speaking", look.live_preview, quietly("interface.live_preview")),
    );
    words.hidden = look.overlay_design === "mini";
    const glass = row(
      "Clear glass",
      "Lets the colours of the screen shine through the mini.",
      toggle("Clear glass", look.glass, quietly("interface.glass")),
    );
    glass.hidden = look.overlay_design !== "mini";
    const choose = async (design) => {
      words.hidden = design === "mini";
      glass.hidden = design !== "mini";
      try {
        await set("interface.overlay_design")(design);
        // So that it is seen where it will be.
        await call("demonstrate_overlay");
      } catch {
        draw();
      }
    };
    return [
      part(
        "Design",
        h(
          "div",
          { class: "row designs-row" },
          h("div", { class: "row-text" }, h("h3", {}, "What you see"), h("p", {}, "Choose one and it shows itself for a moment. Esc sends it away at any time.")),
          designChoice(look.overlay_design, choose),
        ),
        row(
          "Where it appears",
          null,
          segmented(
            "Where it appears",
            [
              ["top", "Top"],
              ["bottom", "Bottom"],
            ],
            look.overlay,
            (edge) =>
              set("interface.overlay")(edge)
                .then(() => call("demonstrate_overlay"))
                .catch(draw),
          ),
        ),
        words,
        glass,
      ),
      part(
        "Window",
        row(
          "Theme",
          null,
          segmented(
            "Theme",
            [
              ["system", "System"],
              ["light", "Light"],
              ["dark", "Dark"],
            ],
            look.theme,
            quietly("interface.theme"),
          ),
        ),
        row(
          "Start with Windows",
          "Bolo then waits next to the clock, without a window.",
          toggle("Start with Windows", look.start_with_system, quietly("interface.start_with_system")),
        ),
        row(
          "Open this window at the start",
          "When you start Bolo yourself. The key works without it too.",
          toggle("Open this window at the start", !look.start_hidden, (value) => quietly("interface.start_hidden")(!value)),
        ),
        row(
          "Quit Bolo",
          "Closing the window leaves Bolo next to the clock. This ends it.",
          button("Quit", () => call("window_action", { action: "quit" })),
        ),
      ),
    ];
  }),

  assistant: page((config, { quietly }) => {
    const field = h("textarea", {
      rows: 2,
      "aria-label": "A command to try",
      placeholder: "notepad kholo aur kal ki meeting ka agenda likho",
      maxLength: 1000,
    });
    const answer = h("div", { class: "plan", "aria-live": "polite" });
    const ask = button("Show the plan", async () => {
      const text = field.value.trim() || field.placeholder;
      ask.disabled = true;
      fill(answer, h("p", { class: "quiet" }, "Working it out…"));
      try {
        const plan = await call("plan_assistant", { text });
        fill(answer, planView(plan));
      } catch (problem) {
        fill(answer, h("p", { class: "problem" }, String(problem)));
      }
      ask.disabled = false;
    });
    return [
      rows(
        row(
          "Key to hold",
          "Hold it and say what Bolo should do, in Roman Urdu or English. There is no assistant until you choose a key. Ctrl+Space works well: press both in any order, and let go when you are done.",
          shortcutButton("assistant"),
        ),
        row(
          "Write Notepad drafts without asking",
          "Otherwise Bolo shows what it will write first. Tap the key to do it, press Esc to stop, or hold the key and say something else.",
          toggle("Write Notepad drafts without asking", config.assistant.quick_drafts, quietly("assistant.quick_drafts")),
        ),
      ),
      h("h2", { class: "group" }, "What it can do"),
      rows(
        row("Open an app or a folder", "Any app of the Start menu, and your own folders: “open WhatsApp”, “calculator kholo”, “open downloads”. An app that is open already comes to the front."),
        row(
          "Write",
          "Into the app it just opened, or the one in front: “notepad kholo aur leave application likho”. Notepad, Word, Excel and the like get a new document; elsewhere the text goes where the cursor is. After “type” or “likho ke”, your own words are written as you said them.",
        ),
        row("Open a page or search the web", "In your browser: “youtube kholo”, “Lahore ka mausam search karo”."),
        row("Close an app", "“Close Chrome”, “ye program band karo”. Bolo always asks first, and points out unsaved work where the app shows it."),
        row("Tell the time", "“What time is it?”, “aaj kya tareekh hai?”. Ask “what can you do?” if you are not sure."),
        row("Nothing else", "Bolo never opens command lines, runs commands, or deletes, sends or buys anything."),
      ),
      h("h2", { class: "group" }, "Try a command"),
      h(
        "section",
        { class: "assistant-try" },
        h("p", { class: "quiet" }, "This only shows the plan. Nothing is opened or written."),
        field,
        h("div", { class: "buttons" }, ask),
        answer,
      ),
    ];
  }),

  shortcuts: page((config, { quietly, redraw }) =>
    rows(
      row("Dictate", "Works in every app. Click it to choose another key.", shortcutButton("dictate")),
      row(
        "How the key works",
        {
          hold: "Records only while you hold it. A tap does nothing.",
          smart: "Hold it while you speak, or tap it once to talk hands-free and again to finish.",
          toggle: "Press once to start and once more to finish.",
        }[config.hotkeys.behavior],
        segmented(
          "How the key works",
          [
            ["hold", "Hold"],
            ["smart", "Hold or tap"],
            ["toggle", "Press"],
          ],
          config.hotkeys.behavior,
          redraw("hotkeys.behavior"),
        ),
      ),
      config.hotkeys.behavior !== "hold" &&
        row(
          "Finish after a pause",
          "Hands-free only.",
          select(
            "Finish after a pause",
            [
              [0, "Never"],
              [1500, "1.5 seconds"],
              [2500, "2.5 seconds"],
              [4000, "4 seconds"],
            ],
            config.audio.auto_stop_silence_ms,
            (value) => quietly("audio.auto_stop_silence_ms")(Number(value)),
          ),
        ),
      row("Next mode", "Switches to the next mode without opening Bolo.", shortcutButton("next_mode")),
      row("Insert again", "Inserts your last dictation once more.", shortcutButton("paste_last")),
    ),
  ),

  microphone: page((config, { quietly, redraw, onLeave }) => {
    const meter = createMeter();
    const volume = h("span", {});
    const lift = row(
      "Also raise Windows input volume",
      volume,
      toggle("Raise the input volume in Windows", config.audio.boost && config.audio.raise_input_volume, quietly("audio.raise_input_volume"), {
        disabled: !config.audio.boost,
      }),
    );
    lift.hidden = true;
    onLeave(meter.stop);
    call("microphone_status")
      .then((microphone) => {
        if (microphone?.volume !== null && microphone?.volume !== undefined) {
          const share = Math.round(microphone.volume * 100);
          lift.hidden = false;
          volume.textContent = microphone.muted || !share
            ? "Your microphone is muted or at zero. Bolo won’t unmute it."
            : `While dictating, this can affect other apps too. Restores your previous level (currently ${share}%) when you stop.`;
        }
      })
      .catch(() => {});
    return [
      rows(row("Device", null, microphoneField(config.audio.microphone, redraw("audio.microphone")))),
      meter.element,
      rows(
        row(
          "Boost a quiet microphone",
          "Automatically lift quiet speech in dictation and meetings by up to 30 dB. Normal speech stays unchanged.",
          toggle("Boost a quiet microphone", config.audio.boost, redraw("audio.boost")),
        ),
        lift,
        row("Start and stop sounds", null, toggle("Start and stop sounds", config.audio.sounds, quietly("audio.sounds"))),
      ),
    ];
  }),

  speech: page(
    (config, { quietly, redraw }) =>
      rows(
        takesLanguage() &&
          row(
            "Language you speak",
            "Naming it is more reliable than letting the model find out.",
            select("Language you speak", LANGUAGES, config.speech.language, quietly("speech.language")),
          ),
        row(
          "Speed or accuracy",
          config.speech.window_seconds >= 30
            ? "Listens to longer pieces at a time. Better with background noise, but about twice the wait."
            : "Quick, and just as accurate when it is reasonably quiet around you.",
          segmented(
            "Speed or accuracy",
            [
              [15, "Fast"],
              [30, "Noisy room"],
            ],
            config.speech.window_seconds >= 30 ? 30 : 15,
            redraw("speech.window_seconds"),
          ),
        ),
        row(
          "Work ahead during pauses",
          "Starts writing whenever you hesitate, so the text is ready sooner. Uses more power.",
          toggle("Work ahead during pauses", config.speech.transcribe_during_pauses, quietly("speech.transcribe_during_pauses")),
        ),
        row(
          "Run speech on",
          state.speech.notice ?? (state.speech.device ? `Now on ${state.speech.device}.` : null),
          select("Run speech on", DEVICES, config.speech.device, redraw("speech.device")),
        ),
        config.speech.device !== "cpu" &&
          row(
            "Go first on the graphics card",
            "Dictation does not wait for other programs that keep the card busy. A card that also draws your screen is left alone.",
            toggle("Go first on the graphics card", config.speech.go_first, quietly("speech.go_first")),
          ),
        row(
          "Free memory when idle",
          "The next dictation then takes a few seconds longer.",
          select("Free speech memory when idle", IDLE, config.speech.unload_after_minutes, (value) =>
            quietly("speech.unload_after_minutes")(Number(value)),
          ),
        ),
      ),
    ["status"],
  ),

  rewriting: page(({ llm }, { quietly, redraw }) => {
    const { language } = state;
    const status =
      language.message ??
      { ready: `Ready: ${language.model} on ${language.device}.`, starting: "Loading…", stopped: "Loads when you dictate." }[language.state];
    const url = (path, value) =>
      h("input", {
        type: "url",
        value,
        "aria-label": "Address",
        spellcheck: false,
        onChange: (event) => redraw(path)(event.target.value.trim()),
      });
    return rows(
      row(
        "Language model",
        status,
        select(
          "Language model",
          [
            ["built_in", "Built in"],
            ["ollama", "Ollama"],
            ["llama_cpp", "llama.cpp server"],
            ["off", "Off"],
          ],
          llm.provider,
          redraw("llm.provider"),
        ),
      ),
      llm.provider === "ollama" && row("Ollama address", null, url("llm.ollama_url", llm.ollama_url)),
      llm.provider === "ollama" && row("Ollama model", null, ollamaField(llm, redraw("llm.ollama_model"))),
      llm.provider === "llama_cpp" && row("Server address", null, url("llm.llama_cpp_url", llm.llama_cpp_url)),
      llm.provider !== "off" &&
        row(
          "Check every rewrite",
          "Compares the result with what you said. If words, numbers or addresses were made up, your exact words are used.",
          toggle("Check every rewrite", llm.strict, quietly("llm.strict")),
        ),
      llm.provider !== "off" &&
        row(
          "Give up after",
          "Then your exact words are inserted.",
          select(
            "Give up after",
            [
              [4000, "4 seconds"],
              [8000, "8 seconds"],
              [12000, "12 seconds"],
              [30000, "30 seconds"],
            ],
            llm.timeout_ms,
            (value) => quietly("llm.timeout_ms")(Number(value)),
          ),
        ),
      llm.provider === "built_in" &&
        row("Run it on", null, select("Run the language model on", DEVICES, llm.device, quietly("llm.device"))),
      llm.provider === "built_in" &&
        row(
          "Free memory when idle",
          null,
          select("Free language memory when idle", IDLE, llm.unload_after_minutes, (value) =>
            quietly("llm.unload_after_minutes")(Number(value)),
          ),
        ),
    );
  }, ["status"]),

  models: renderModels,

  inserting: page((config, { quietly, redraw }) =>
    rows(
      config.output.method !== "copy_only" &&
        row(
          "Also copy it to the clipboard",
          "If the text went to the wrong place, press Ctrl+V where you want it. It replaces what you had copied before.",
          toggle("Also copy it to the clipboard", config.output.keep_copy, redraw("output.keep_copy")),
        ),
      row(
        "Method",
        {
          paste: "Fastest.",
          type: "Sends key presses. Slower, for programs that do not let anybody paste.",
          copy_only: "Only copies the text. You paste it yourself.",
        }[config.output.method],
        segmented(
          "Method",
          [
            ["paste", "Paste"],
            ["type", "Type"],
            ["copy_only", "Copy only"],
          ],
          config.output.method,
          redraw("output.method"),
        ),
      ),
      config.output.method === "paste" &&
        !config.output.keep_copy &&
        row(
          "Put the clipboard back",
          "What you had copied before is there again. Dictated text also stays out of the Windows clipboard history.",
          toggle("Put the clipboard back", config.output.restore_clipboard, quietly("output.restore_clipboard")),
        ),
      row(
        "Add a space at the end",
        "So the next dictation does not stick to this one.",
        toggle("Add a space at the end", config.output.trailing_space, quietly("output.trailing_space")),
      ),
    ),
  ),

  meetings: page(
    ({ meetings }, { quietly }) => {
      const speakers = state.models.find((model) => model.id === "speakers");
      const install = () => call("install_models", { ids: ["speakers"] }).catch((problem) => toast(String(problem), "problem"));
      return rows(
        row(
          "Record the other side",
          "What the computer plays, so their voices are in the transcript too.",
          toggle("Record the other side", meetings.capture_system_audio, quietly("meetings.capture_system_audio")),
        ),
        row(
          "Tell the others apart",
          `Gives every remote voice a lane of its own. You can put in their names afterwards.${
            speakers?.installed ? "" : ` Needs a model of ${megabytes(speakers.missing)}.`
          }`,
          speakers?.installed
            ? toggle("Tell the others apart", meetings.detect_speakers, quietly("meetings.detect_speakers"))
            : button(state.install?.wanted === "speakers" ? "Downloading…" : "Download", install, { disabled: Boolean(state.install) }),
        ),
        row(
          "Write notes afterwards",
          "A summary with decisions, action items and open questions, written on this computer.",
          toggle("Write notes afterwards", meetings.summarize, quietly("meetings.summarize")),
        ),
        row(
          "Your name",
          "So the notes can say who promised what.",
          h("input", {
            type: "text",
            value: meetings.my_name,
            placeholder: state.account_name ?? "Me",
            "aria-label": "Your name in the notes",
            maxLength: 40,
            onChange: (event) => quietly("meetings.my_name")(event.target.value.trim()),
          }),
        ),
        row(
          "Keep the recordings",
          "So you can listen to them in the transcript. About 230 MB for an hour.",
          toggle("Keep the recordings", meetings.keep_audio, quietly("meetings.keep_audio")),
        ),
      );
    },
    ["models", "install"],
  ),

  privacy(container, open) {
    const permissions = h("section", { class: "rows" });
    const network = h("span", {});
    const draw = page((config, { quietly, redraw }) => [
      rows(
        row("Connections right now", network, null),
        row(
          "Allow local network",
          "Lets you use a language model on another computer at home or at work. The internet stays blocked.",
          toggle("Allow local network", config.network.allow_lan, redraw("network.allow_lan")),
        ),
      ),
      part(
        "History",
        row("Keep a history", "Stored only on this computer.", toggle("Keep a history", config.history.enabled, quietly("history.enabled"))),
        row(
          "Delete old dictations",
          "Files and meetings are kept.",
          select(
            "Delete old dictations",
            [
              [0, "Never"],
              [1, "After a day"],
              [7, "After a week"],
              [30, "After a month"],
              [365, "After a year"],
            ],
            config.history.keep_days,
            (value) => quietly("history.keep_days")(Number(value)),
          ),
        ),
        row("Keep the audio of dictations", null, toggle("Keep the audio of dictations", config.history.keep_audio, quietly("history.keep_audio"))),
        row(
          "Delete everything",
          "All dictations, transcripts, notes and meeting recordings.",
          button(
            "Delete history",
            async () => {
              if (await confirmAction("Delete the whole history with all meeting recordings? This cannot be undone.", "Delete everything")) {
                await call("clear_history");
                state.last = null;
                toast("History deleted");
              }
            },
            { kind: "danger" },
          ),
        ),
      ),
      h("h2", { class: "group" }, "Permissions"),
      permissions,
    ])(container, open);

    async function look() {
      const [report, granted] = await Promise.all([call("network_report"), call("permissions")]);
      network.textContent = networkText(report);
      fill(
        permissions,
        granted.map((permission) =>
          row(
            h("span", { class: `lamp ${{ granted: "good", denied: "bad", unknown: "idle" }[permission.state]}` }, permission.name),
            permission.explanation,
            permission.action &&
              button(permission.action, () =>
                permission.id === "insert" ? restartAsAdministrator() : call("open_permission", { id: permission.id }),
              ),
          ),
        ),
      );
    }
    look();
    const timer = setInterval(look, 5000);
    return () => {
      clearInterval(timer);
      draw();
    };
  },

  about(container, open) {
    const version = h("div", {});
    const news = h("div", {});
    const stop = page((config, { quietly, redraw }) => [
      rows(
        version,
        state.update.supported &&
          row(
            "Look for new versions",
            "Every half hour Bolo asks GitHub and gets a new version ready.",
            toggle("Look for new versions", config.updates.automatic, redraw("updates.automatic")),
          ),
        state.update.supported &&
          config.updates.automatic &&
          row(
            "Install them by themselves",
            "When you have not touched the computer for two minutes and Bolo is not busy, it installs the new version and then shows what is new. Off: Bolo asks first.",
            toggle("Install them by themselves", config.updates.install_by_itself, quietly("updates.install_by_itself")),
          ),
        row("Your data", state.data_folder, button("Open folder", () => call("open_data_folder"))),
      ),
      news,
    ])(container, open);

    function draw() {
      const { state: step, release, looked_ms: looked, share, message, supported } = state.update;
      const busy = ["looking", "fetching", "installing"].includes(step);
      const byItself = state.config.updates.automatic && state.config.updates.install_by_itself;
      const text = {
        idle: looked > 0 ? `Last looked: ${when(looked)}.` : "Bolo has not looked for a newer one yet.",
        looking: "Asking GitHub…",
        newest: `This is the newest version. Last looked: ${when(looked)}.`,
        fetching: release && `Downloading version ${release.version}, ${Math.round((share ?? 0) * 100)}\u00a0% of ${megabytes(release.bytes)}.`,
        ready:
          release &&
          (byItself
            ? `Version ${release.version} is ready. It installs itself the next time you take a break.`
            : `Version ${release.version} is ready to be installed.`),
        installing: "Installing. Bolo closes and comes back by itself.",
        failed: message,
      }[step];
      fill(
        version,
        row(
          `Bolo ${state.version}`,
          supported ? text : "New versions are on GitHub.",
          supported &&
            button(step === "ready" ? "See what is new" : "Look now", () => call(step === "ready" ? "show_update" : "look_for_update"), {
              disabled: busy,
            }),
        ),
      );
    }

    // Bolo carries the notes of every version with it, so they need no internet.
    call("release_notes").then((everything) => {
      fill(
        news,
        h("h2", { class: "group" }, "What is new"),
        h(
          "section",
          { class: "rows news" },
          everything.map((entry, index) =>
            h(
              "details",
              { class: "fold news-version", open: index === 0 },
              h("summary", {}, h("h3", {}, `Bolo ${entry.version}`), entry.version === state.version && h("span", { class: "tag" }, "This one")),
              h("div", { class: "news-text" }, markdown(entry.text)),
            ),
          ),
        ),
      );
    });
    draw();
    const unwatch = watch("update", draw);
    return () => {
      unwatch();
      stop();
    };
  },
};

/** The speech model in use can be told which of many languages is spoken. */
function takesLanguage() {
  const { model } = state.config.speech;
  const spec = state.models.find((candidate) => (model ? candidate.id === model : candidate.name === state.speech.model));
  // Nothing is known about a model file of the user's own.
  return spec ? spec.takes_language : Boolean(model);
}

function microphoneField(current, onChange) {
  const field = select("Microphone", [["", "System default"]], current ?? "", (value) => onChange(value || null));
  call("microphones")
    .then((microphones) => {
      const standard = microphones.find((microphone) => microphone.is_default);
      if (standard) {
        field.options[0].textContent = `System default (${standard.name})`;
      }
      field.append(
        ...microphones.map((microphone) => h("option", { value: microphone.id, selected: microphone.id === current }, microphone.name)),
      );
    })
    .catch((problem) => toast(String(problem), "problem"));
  return field;
}

function ollamaField(llm, onChange) {
  const field = select("Ollama model", [[llm.ollama_model, llm.ollama_model || "Choose a model"]], llm.ollama_model, onChange);
  call("ollama_models", { url: llm.ollama_url })
    .then((models) => field.append(...models.filter((name) => name !== llm.ollama_model).map((name) => h("option", { value: name }, name))))
    .catch(() => {});
  return field;
}

function networkText(report) {
  const outside = [...new Set(report.outside)].join(", ");
  if (!report.known) {
    return "This system does not tell which program owns a connection.";
  }
  if (report.errands.length > 0) {
    const reasons = { models: "downloading what you asked for", update: "looking for a new version on GitHub" };
    return `Open for ${report.errands.map((errand) => reasons[errand]).join(" and ")}${outside && `: ${outside}`}.`;
  }
  if (!outside) {
    return `None leave this computer${report.enforced ? ", and Windows stops any that would try" : ""}.`;
  }
  return report.enforced ? `Windows is stopping an attempt to reach ${outside}.` : `To another computer: ${outside}`;
}
