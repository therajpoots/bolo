// Sample data for working on the interface in an ordinary browser. Serve this
// folder and open index.html. ?page=meetings opens a page, with &entry=98 one
// meeting and with ?page=settings&section=microphone a part of the settings.
// ?scene=setup shows the first start, ?scene=recording a dictation, ?scene=quiet
// one with a quiet microphone, ?scene=meeting a meeting, ?scene=empty Bolo before
// anything was said, ?scene=trouble a program where the key does nothing and a
// full graphics card, ?theme=light or dark the colours. overlay.html is what
// shows above other windows, with ?design=mini the small one, and with
// ?scene=recording, quiet, question or failed something to show. update.html asks about a
// new version, with ?scene=stuck that cannot be installed. The program itself
// never loads this file.

import { loudness } from "./voice.js";

const options = new URLSearchParams(location.search);
const scene = options.get("scene") ?? "";
const MINUTE = 60_000;
const HOUR = 60 * MINUTE;
const GB = 2 ** 30;

const mode = (id, name, description, kind, prompt = "", more = {}) => ({
  id,
  name,
  description,
  kind,
  prompt,
  examples: [],
  context: "none",
  keep_language: false,
  apps: [],
  ...more,
});

const config = {
  version: 4,
  hotkeys: { dictate: "RightCtrl", behavior: "hold", next_mode: "Ctrl+Shift+M", paste_last: "", assistant: options.has("assistant") ? "RightAlt" : "" },
  audio: {
    microphone: null,
    boost: true,
    raise_input_volume: false,
    max_seconds: 600,
    auto_stop_silence_ms: 0,
    sounds: true,
  },
  speech: {
    model: "",
    language: "auto",
    device: "auto",
    go_first: true,
    threads: 0,
    window_seconds: 15,
    transcribe_during_pauses: true,
    hint_vocabulary: false,
    unload_after_minutes: 0,
  },
  llm: {
    provider: "built_in",
    model: "",
    ollama_url: "http://127.0.0.1:11434",
    ollama_model: "",
    llama_cpp_url: "http://127.0.0.1:8080",
    device: "auto",
    timeout_ms: 12000,
    strict: true,
    unload_after_minutes: 20,
  },
  network: { allow_lan: false },
  output: { method: "paste", keep_copy: true, restore_clipboard: true, restore_delay_ms: 350, trailing_space: true, apps: [] },
  history: { enabled: true, keep_days: 0, keep_audio: false },
  meetings: { capture_system_audio: true, detect_speakers: true, summarize: true, my_name: "", notes_prompt: "", keep_audio: true },
  interface: {
    theme: options.get("theme") ?? "system",
    overlay_design: options.get("design") ?? "bar",
    overlay: options.get("edge") ?? "top",
    live_preview: true,
    glass: true,
    start_hidden: false,
    start_with_system: false,
  },
  assistant: { quick_drafts: false, search: "https://www.google.com/search?q={query}" },
  updates: { automatic: true, install_by_itself: true },
  active_mode: "clean",
  modes: [
    mode("raw", "Raw", "Exact words, no rewriting. Fastest.", "raw"),
    mode(
      "clean",
      "Clean",
      "Punctuation, casing and small slips. Same words, same language.",
      "fix",
      "You correct dictated text. The speaker mixes Roman Urdu and English.\nAdd punctuation and capital letters. Remove filler sounds and accidental repeats.\nKeep every other word, its order and its language.",
      {
        examples: [
          {
            spoken: "um can you tell me what is the the capital of france",
            written: "Can you tell me what is the capital of France?",
          },
          {
            spoken: "kya tum ne github pe code push kar diya hai mujhe review karna hai",
            written: "Kya tum ne GitHub pe code push kar diya hai? Mujhe review karna hai.",
          },
        ],
      },
    ),
    mode("email", "Email", "A clear, polite email from rough speech.", "rewrite", "You turn dictated notes into a short, polite email body."),
    mode("chat", "Slack / chat", "Short, friendly message for Slack, Teams or WhatsApp.", "rewrite", "You tidy a dictated chat message.", {
      apps: ["slack.exe"],
    }),
    mode("commit", "Commit / PR note", "A git commit message or pull request note in English.", "rewrite", "You write a git commit message."),
    mode("markdown", "Markdown", "Headings, lists and code formatting from spoken notes.", "rewrite", "You format dictated notes as clean Markdown."),
    mode("english", "To English", "Speak Urdu, get natural English.", "rewrite", "You translate dictated Roman Urdu into natural English."),
    mode(
      "agent",
      "Agent prompt",
      "A clear task for a coding agent such as Claude Code, Codex or Cursor.",
      "rewrite",
      "You turn a dictated idea into a prompt for a coding agent.",
    ),
    mode("edit", "Edit selection", "Select text, then say how to change it.", "rewrite", "You edit the text given as context.", {
      context: "selection",
    }),
  ],
  vocabulary: {
    terms: ["Ayesha", "Karachi", "PostgreSQL", "TypeScript", "Easypaisa"],
    replacements: [
      { from: "new line", to: "\\n", match_case: false },
      { from: "pg", to: "PostgreSQL", match_case: false },
    ],
  },
};

const originals = structuredClone(config.modes);
if (options.has("changed")) {
  // As if somebody had pressed the wrong button.
  Object.assign(config.modes[0], { kind: "fix", prompt: "You tidy dictated text. Keep the wording and the language." });
}

const isNew = scene === "setup";
const ENGINES = { speech: 19e6, language: 31e6, speakers: 0 };
const model = (id, role, name, summary, languages, license, bytes, memory, more = {}) => ({
  id,
  role,
  name,
  summary,
  languages,
  license,
  bytes,
  memory_mb: memory,
  commercial_use: !license.startsWith("Personal"),
  takes_language: false,
  installed: false,
  missing: more.installed ? 0 : bytes + ENGINES[role],
  recommended: false,
  ...more,
});

const models = [
  model("roman-urdu-turbo", "speech", "Roman Urdu Turbo", "Trained on Pakistani Urdu mixed with English. Writes Roman Urdu directly and handles plain English too.", "Roman Urdu, English, mixed", "Personal and non-commercial use", 619_628_288, 900, { installed: !isNew, recommended: true }),
  model("roman-urdu-turbo-q4", "speech", "Roman Urdu Turbo, smaller", "The same model at a lower precision for computers with little memory.", "Roman Urdu, English, mixed", "Personal and non-commercial use", 536_069_888, 800),
  model("roman-urdu-turbo-q8", "speech", "Roman Urdu Turbo, high precision", "The same model with less compression.", "Roman Urdu, English, mixed", "Personal and non-commercial use", 886_381_920, 1200),
  model("hinglish-apex", "speech", "Hinglish Apex", "Roman output with punctuation, trained on Hindi. The choice for commercial work; it misses some Urdu words.", "Roman Hindi/Urdu, English, mixed", "Apache 2.0", 574_041_195, 850),
  model("whisper-turbo", "speech", "Whisper Large v3 Turbo", "OpenAI's general model for 100 languages. Writes Urdu in Urdu script.", "100 languages", "MIT", 619_628_096, 900, { takes_language: true }),
  model("parakeet-v3", "speech", "Parakeet TDT 0.6B v3", "NVIDIA's fast model for English and other European languages. No Urdu.", "English and 24 European languages", "CC BY 4.0", 485_425_504, 700),
  model("hinglish-swift", "speech", "Hinglish Swift", "A tiny Roman Hindi/Urdu model for old computers. Quick, but makes more mistakes.", "Roman Hindi/Urdu, English", "Apache 2.0", 84_961_984, 250),
  model("tinyasr-english", "speech", "TinyASR English", "Telegram's tiny model: quick on any processor, with punctuation. For English only.", "English", "Apache 2.0", 33_400_935, 150, { missing: 33_400_935 + 1_936_861 }),
  model("tinyasr-urdu", "speech", "TinyASR Urdu", "Telegram's tiny model for Urdu: quick on any processor, with punctuation. Writes Urdu script, not Roman Urdu.", "Urdu in Urdu script", "Apache 2.0", 31_845_582, 150, { missing: 31_845_582 + 1_936_861 }),
  model("speakers", "speakers", "Speaker detection", "Tells the people in a meeting apart. Optional.", "", "OpenMDW 1.1", 108_664_384, 400, { installed: !isNew }),
  model("qwen3.5-2b", "language", "Qwen3.5 2B", "Fixes punctuation, casing and slips, and rewrites for email or chat. Light and reliable.", "", "Apache 2.0", 1_280_835_840, 1800, { installed: !isNew, recommended: true }),
  model("qwen3.5-0.8b", "language", "Qwen3.5 0.8B", "For computers with little memory. Good punctuation, but more of its rewrites are rejected.", "", "Apache 2.0", 532_517_120, 900),
  model("qwen3.5-4b", "language", "Qwen3.5 4B", "Better at translation and meeting notes. Needs a GPU with 6 GB or some patience.", "", "Apache 2.0", 2_740_937_888, 3400),
  model("lfm3-1.7b", "language", "LFM3 1.7B", "Liquid AI's newest small model. Does every mode, like Qwen, and is quick on the processor. Less proven with Roman Urdu.", "", "LFM Open License 1.0", 1_099_627_808, 1600),
  model("s1-mini", "language", "S1-mini by Superwhisper", "Superwhisper's cleanup model. Applies corrections like \"Friday, no, Thursday\" and writes numbers, dates and email addresses properly.", "English", "Apache 2.0 and its name kept", 484_219_808, 1200, { cleanup: "plain" }),
  model("speakoflow-mini", "language", "SpeakoFlow Mini", "Applies the corrections you say and leaves everything else exactly as you said it. Rarely touches text that was right.", "English", "Apache 2.0", 541_903_616, 800, { cleanup: "plain" }),
  model("quill-0.8b", "language", "Quill 0.8B", "Removes fillers, stutters and false starts and adds punctuation, without rephrasing anything. Quick on any processor.", "English", "Apache 2.0", 529_296_832, 800, { cleanup: "plain" }),
  model("quill-2b", "language", "Quill 2B", "Quill with some light tidying on top. Slower and twice the memory.", "English", "Apache 2.0", 1_274_396_096, 1600, { cleanup: "plain" }),
  model("flowscribe-350m", "language", "FlowScribe 350M", "The smallest. Applies corrections, spoken punctuation and your vocabulary, and lays out emails and chat messages.", "English", "Apache 2.0", 366_195_232, 550, { cleanup: "plain" }),
  model("mumble-cleanup", "language", "Mumble Cleanup", "Removes fillers, repeats and false starts and fixes punctuation, without rewording. The llama.cpp build of Mumble's model, retrained in two stages.", "English", "Apache 2.0", 397_807_904, 600, { cleanup: "plain" }),
];

const RELEASE = {
  version: "0.5.2",
  notes:
    "**Telegram's TinyASR: speech recognition in 33 MB.**\n\n- Two new speech models under *Settings → Models*: *TinyASR English* and *TinyASR Urdu*, by Telegram. Each is a 33 MB download, needs about 150 MB of memory and is quick on any processor, with punctuation and capital letters. Two minutes of speech take a few seconds.\n- *TinyASR Urdu* writes Urdu in Urdu script, not Roman Urdu. For Roman Urdu, keep *Roman Urdu Turbo*.\n- Names and words in your *Vocabulary* help TinyASR as well.",
  published: "2026-12-31T15:00:00Z",
  page: "https://github.com/therajpoots/bolo/releases/tag/v0.5.2",
  bytes: 11_600_000,
};
let update = location.pathname.includes("update")
  ? { supported: true, state: "ready", release: RELEASE, looked_ms: Date.now() }
  : { supported: true, state: "idle", release: null, looked_ms: Date.now() - 5 * HOUR };

/** The same numbers every time. */
function dice(seed) {
  let value = seed;
  return () => {
    value = (value * 16_807) % 2_147_483_647;
    return value / 2_147_483_647;
  };
}

// ---- A meeting ---------------------------------------------------------------

const SAID = [
  ["Bilal", "Theek hai, sab log aa gaye hain, to pehle release ki baat kar lete hain."],
  ["Me", "Backend is ready. Sirf payment ka testing reh gaya hai, wo staging pe hona hai."],
  ["Bilal", "Main kal tak staging pe test kar loon ga. Sandbox ki keys mil gayi hain."],
  ["Sara", "Ek masla hai. Login page pe slow network mein spinner atak jata hai."],
  ["Sara", "Retry ka timeout five seconds hai, wo kam hai. Mera khayal hai ten kar dein."],
  ["Me", "Haan, ten seconds theek hai. Main aaj hi change kar deta hoon."],
  ["Bilal", "Is ke ilawa koi blocker?"],
  ["Sara", "Nahi, design final hai. Sirf empty state ka text reh gaya hai."],
  ["Me", "Text main likh doon ga, short rakhna hai."],
  ["Bilal", "Achha. Release kab karein? Client ne Thursday bola tha, lekin Friday bhi chal sakta hai."],
  ["Me", "Thursday evening ko karte hain. Friday ko kuch toot gaya to weekend kharab ho ga."],
  ["Sara", "Agreed. Thursday evening."],
  ["Bilal", "To decision ye hai ke Thursday evening ko release. Release note kaun likhe ga?"],
  ["Sara", "Main likh deti hoon, Wednesday tak bhej doon gi."],
  ["Bilal", "Support team ko bhi batana hai. Un ko training chahiye ya sirf ek document kaafi hai?"],
  ["Me", "Ye abhi clear nahi. Un ke lead se poochna pare ga."],
  ["Bilal", "Theek hai, isko open rakhte hain. Analytics ka kya hua?"],
  ["Sara", "Events lag gaye hain. Dashboard mein sirf checkout wala funnel missing hai."],
  ["Me", "Funnel release ke baad bhi ho sakta hai. Is mein risk nahi lena chahiye."],
  ["Bilal", "Sahi hai, funnel release ke baad."],
  ["Sara", "Aur dark mode mein ek button ka contrast kam tha, wo maine theek kar diya hai."],
  ["Bilal", "Zabardast. Koi aur baat?"],
  ["Me", "Bas, on-call kaun hai Thursday ko?"],
  ["Bilal", "Main hoon. Phone on rahe ga."],
  ["Sara", "Shukriya, Thursday ko milte hain."],
];

const roll = dice(7);
let clockMs = 1800;
const segments = SAID.map(([speaker, text]) => {
  const start_ms = Math.round(clockMs);
  const end_ms = Math.round(start_ms + 900 + text.length * (62 + roll() * 26));
  clockMs = end_ms + 250 + roll() ** 3 * 4200;
  return { speaker, text, start_ms, end_ms };
});
const MEETING_MS = Math.round(clockMs + 900);

/** Loudness as Bolo measures it in the two recordings. */
function loudnessOf(isMine) {
  const count = 1200;
  return Array.from({ length: count }, (_, index) => {
    const at = (index / count) * MEETING_MS;
    const speaks = segments.some((said) => (said.speaker === "Me") === isMine && at >= said.start_ms && at <= said.end_ms);
    return Math.round(speaks ? 60 + 180 * roll() ** 0.7 : 3 * roll());
  });
}
const recordingLoudness = { microphone: loudnessOf(true), system: loudnessOf(false) };

/** Who speaks in a meeting that is only seen in the list. */
function stripOf(voices, seed) {
  const next = dice(seed);
  let voice = 1;
  return Array.from({ length: 120 }, () => {
    if (next() < 0.28) {
      voice = Math.floor(next() * (voices + 1));
    }
    return voice;
  });
}

const NOTES = `## Summary
The team agreed to release on Thursday evening. The backend is ready and the design is final; payments still need a test on staging. The login page gets a longer retry timeout, because its spinner hangs on slow networks.

## Decisions
- Release on Thursday evening, not on Friday
- Raise the retry timeout of the login page from 5 to 10 seconds
- The checkout funnel in the analytics waits until after the release

## Action items
- [ ] **Bilal**: Test payments on staging (tomorrow)
- [x] **Ayesha**: Raise the retry timeout to 10 seconds (today)
- [ ] **Ayesha**: Write the text of the empty state
- [ ] **Sara**: Write the release note (Wednesday)

## Open questions
- Does the support team need training, or is a document enough?`;

let entries = [
  {
    kind: "dictation",
    created_ms: Date.now() - 2 * MINUTE,
    mode: "Clean",
    app: "WhatsApp.exe",
    raw_text: "assalam o alaikum ayesha kal ki meeting 3 baje hai to please time pe aa jana aur wo report bhi le aana",
    final_text: "Assalam o alaikum Ayesha, kal ki meeting 3 baje hai to please time pe aa jana, aur wo report bhi le aana.",
    duration_ms: 7400,
    speech_ms: 780,
    rewrite_ms: 1040,
  },
  {
    kind: "dictation",
    created_ms: Date.now() - 11 * MINUTE,
    mode: "Agent prompt",
    app: "WindowsTerminal.exe",
    raw_text:
      "login page pe slow network mein spinner atak jata hai retry ka timeout 5 second se 10 second kar do aur api ko mat chherna",
    final_text:
      "Fix the login page spinner that hangs on slow networks.\n\n## Requirements\n- Raise the retry timeout from 5 to 10 seconds\n\n## Constraints\n- Do not change the API",
    duration_ms: 9800,
    speech_ms: 930,
    rewrite_ms: 1720,
  },
  {
    kind: "dictation",
    created_ms: Date.now() - 24 * MINUTE,
    mode: "Commit / PR note",
    app: "Code.exe",
    raw_text: "login page pe jo null pointer aa raha tha wo fix kiya hai aur retry ka timeout 5 second se 10 second kar diya",
    final_text: "Fix null pointer on login page and raise retry timeout\n\n- Fix the null pointer error on the login page\n- Increase the retry timeout from 5 to 10 seconds",
    duration_ms: 9100,
    speech_ms: 910,
    rewrite_ms: 1490,
  },
  {
    kind: "meeting",
    created_ms: Date.now() - 3 * HOUR,
    title: "Weekly sync",
    final_text: segments.map(({ text }) => text).join(" "),
    notes: NOTES,
    duration_ms: MEETING_MS,
  },
  {
    kind: "dictation",
    created_ms: Date.now() - 26 * HOUR,
    mode: "To English",
    app: "chrome.exe",
    raw_text: "mera laptop kal se on nahi ho raha pata nahi battery ka masla hai ya charger ka",
    final_text: "My laptop has not been turning on since yesterday. I am not sure whether it is the battery or the charger.",
    duration_ms: 6300,
    speech_ms: 690,
    rewrite_ms: 1210,
  },
  {
    kind: "dictation",
    created_ms: Date.now() - 27 * HOUR,
    mode: "Slack / chat",
    app: "slack.exe",
    raw_text: "yaar um chai wala abhi tak nahi aaya main neeche ja ke dekhta hoon",
    final_text: "Yaar, chai wala abhi tak nahi aaya. Main neeche ja ke dekhta hoon.",
    duration_ms: 4200,
    speech_ms: 610,
    rewrite_ms: 820,
  },
  {
    kind: "meeting",
    created_ms: Date.now() - 30 * HOUR,
    title: "Client call, booking app",
    final_text: "Un ko do cheezein chahiye, pehli ye ke booking cancel ho sake.",
    notes: "## Summary\nThe client wants cancellations and a waiting list.\n\n## Decisions\nNone recorded\n\n## Action items\n- [ ] **Bilal**: Send an estimate (Friday)\n- [ ] **Ayesha**: Draw the waiting list\n\n## Open questions\nNone recorded",
    duration_ms: 42 * MINUTE,
  },
  {
    kind: "file",
    created_ms: Date.now() - 50 * HOUR,
    title: "interview-01.m4a",
    final_text: "Aap ne ye kaam kab shuru kiya tha? Main ne do hazaar unnees mein shuru kiya, pehle sirf ek dukaan thi.",
    duration_ms: 18 * MINUTE,
  },
  {
    kind: "meeting",
    created_ms: Date.now() - 98 * HOUR,
    title: "Interview, frontend role",
    final_text: "Apne baare mein thora batayen.",
    notes: "## Summary\nA first interview about earlier projects.\n\n## Decisions\n- Invite to a second round\n\n## Action items\n- [x] **Ayesha**: Send the task\n\n## Open questions\nNone recorded",
    duration_ms: 35 * MINUTE,
  },
].map((entry, index) => ({
  id: 101 - index,
  title: "",
  mode: "",
  app: "",
  raw_text: "",
  notes: "",
  notice: "",
  source: "",
  model: "Roman Urdu Turbo",
  speech_ms: 0,
  rewrite_ms: 0,
  ...entry,
}));

const overviews = {
  98: {
    voices: ["Me", "Bilal", "Sara"],
    strip: Array.from({ length: 120 }, (_, index) => {
      const at = ((index + 0.5) / 120) * MEETING_MS;
      const said = segments.find(({ start_ms, end_ms }) => at >= start_ms && at <= end_ms);
      return said ? ["Me", "Bilal", "Sara"].indexOf(said.speaker) + 1 : 0;
    }),
  },
  95: { voices: ["Me", "Speaker 1", "Speaker 2", "Speaker 3"], strip: stripOf(4, 11) },
  93: { voices: ["Me", "Speaker 1"], strip: stripOf(2, 23) },
};

if (isNew || scene === "empty") {
  entries = [];
}

const jobs = [
  { id: 1, name: "lecture-04.mp4", path: "D:\\Recordings\\lecture-04.mp4", state: "running", progress: 0.42, message: "Transcribing", entry_id: null },
  { id: 2, name: "voice-note.ogg", path: "D:\\Recordings\\voice-note.ogg", state: "done", progress: 1, message: "Shaam ko milte hain, main office se nikal raha hoon.", entry_id: 94 },
  { id: 3, name: "scan.pdf", path: "D:\\Recordings\\scan.pdf", state: "failed", progress: 0, message: "This file contains no audio.", entry_id: null },
];

const WORK = { state: "working", title: "Standup", step: "Transcribing the others", share: 0.4 };
const MEETINGS = {
  meeting: { recording: { id: 123, title: "Weekly sync", microphone: true, system: true, notice: null, marks: [118_000] }, work: { state: "idle" } },
  work: { recording: null, work: WORK },
  done: { recording: null, work: { state: "done", entry_id: 98, notice: null } },
};
let meeting = MEETINGS[scene] ?? { recording: null, work: { state: "idle" } };
let meetingBegun = Date.now() - 754_000;

const snapshot = () => ({
  version: options.get("version") ?? "(preview)",
  config,
  hardware: {
    os: "Windows 11",
    cpu: "Core i7",
    physical_cores: 8,
    logical_cores: 16,
    memory_total: 32 * GB,
    memory_available: 12 * GB,
    disk_free: 80 * GB,
    gpus: [],
  },
  speech: isNew
    ? { state: "not_installed", model: "", device: "", message: null, notice: null }
    : {
        state: "ready",
        model: "Roman Urdu Turbo",
        device: "NVIDIA T1200 Laptop GPU",
        message: null,
        notice: scene === "trouble" ? "The graphics card is full right now, so speech runs on the processor." : null,
      },
  language: isNew
    ? { state: "not_installed", model: "", device: "", message: null }
    : { state: "ready", model: "Qwen3.5 2B", device: "NVIDIA T1200 Laptop GPU", message: null },
  jobs: isNew || scene === "empty" ? [] : jobs,
  meeting,
  models,
  permissions: [
    { id: "microphone", name: "Microphone access", state: "granted", explanation: "Desktop apps may use the microphone.", action: "Open settings" },
    { id: "insert", name: "Working in other apps", state: "granted", explanation: "Windows needs no permission for this.", action: "Restart as administrator" },
  ],
  problems: [],
  out_of_reach: scene === "trouble" ? "Taskmgr" : null,
  data_folder: "C:\\Users\\Ayesha\\AppData\\Local\\Bolo",
  account_name: "Ayesha",
  recommendation: { speech_model: "roman-urdu-turbo", language_model: "qwen3.5-2b", reason: "" },
  update,
});

const handlers = new Map();

export function on(event, handler) {
  handlers.set(event, [...(handlers.get(event) ?? []), handler]);
}

function emit(event, payload) {
  for (const handler of handlers.get(event) ?? []) {
    handler(payload);
  }
}

const pause = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
const stage = (name, message = "", mode = "Clean") =>
  emit("dictation", { type: "stage", stage: name, mode, message, hands_free: false });

let recording = null;
/** Decibels that are added to a quiet microphone. */
const boost = scene === "quiet" ? 17 : 0;

function record() {
  const words = "yaar um deployment abhi fail ho gayi hai logs mein timeout aa raha hai main dekh raha hoon".split(" ");
  let time = 0;
  stage("starting", "", options.get("mode") ?? "Clean");
  stage("recording");
  recording = setInterval(() => {
    time += 0.05;
    emit("dictation", { type: "level", level: loudness(time), seconds: time, boost });
    const heard = words.slice(0, Math.floor(time * 2.4)).join(" ");
    if (heard) {
      emit("dictation", { type: "preview", text: heard });
    }
  }, 50);
}

async function finish() {
  clearInterval(recording);
  recording = null;
  stage("transcribing");
  await pause(700);
  stage("rewriting");
  await pause(900);
  const entry = {
    ...entries[0],
    id: (entries[0]?.id ?? 100) + 1,
    kind: "dictation",
    mode: config.modes.find((mode) => mode.id === config.active_mode)?.name,
    speech_ms: 700,
    rewrite_ms: 900,
    duration_ms: 4200,
    created_ms: Date.now(),
    app: "slack.exe",
    raw_text: "yaar um deployment abhi fail ho gayi hai logs mein timeout aa raha hai main dekh raha hoon",
    final_text: "Yaar, deployment abhi fail ho gayi hai, logs mein timeout aa raha hai. Main dekh raha hoon.",
  };
  entries.unshift(entry);
  stage("done");
  emit("dictation", { type: "finished", entry });
  await pause(420);
  emit("leave");
}

function setMeeting(change) {
  meeting = { ...meeting, ...change };
  emit("meeting", meeting);
}

/** The first side of the meeting speaks for a while, then the other. */
function levels(seconds) {
  const isMine = Math.sin(seconds / 5.3) + Math.sin(seconds / 2.9) > 0.35;
  const quiet = 0.02 * Math.random();
  return {
    seconds,
    microphone: isMine ? loudness(seconds) : quiet,
    system: isMine ? quiet : loudness(seconds + 0.7),
    boost: 12,
  };
}

setInterval(() => meeting.recording && emit("meeting-level", levels((Date.now() - meetingBegun) / 1000)), 100);

let microphoneTest = null;

const commands = {
  snapshot,
  models: () => models,
  save_config({ config: next }) {
    Object.assign(config, next);
    emit("config", config);
    return config;
  },
  toggle_dictation: () => (recording ? finish() : record()),
  list_history: ({ search, kind, limit, offset }) =>
    entries
      .filter((entry) => !kind || entry.kind === kind)
      .filter((entry) => `${entry.title} ${entry.final_text}`.toLowerCase().includes(search.toLowerCase()))
      .slice(offset, offset + limit),
  open_entry({ id }) {
    const entry = entries.find((candidate) => candidate.id === id);
    const hasWords = entry.kind !== "dictation" && !options.has("bare");
    return {
      entry,
      segments: hasWords ? segments : [],
      marks: entry.kind === "meeting" ? [66_000, segments[12].start_ms] : [],
      recording: entry.kind === "meeting",
    };
  },
  delete_entry({ id }) {
    entries = entries.filter((entry) => entry.id !== id);
  },
  rename_entry({ id, title }) {
    entries.find((entry) => entry.id === id).title = title;
  },
  save_notes({ id, notes }) {
    entries.find((entry) => entry.id === id).notes = notes;
  },
  rename_speaker({ id, from, to }) {
    segments.filter(({ speaker }) => speaker === from).forEach((segment) => (segment.speaker = to));
    const entry = entries.find((candidate) => candidate.id === id);
    entry.notes = entry.notes.replaceAll(from, to);
  },
  rewrite_notes: () => pause(1500),
  recording_loudness: ({ id }) => (entries.find((entry) => entry.id === id).kind === "meeting" ? recordingLoudness : null),
  meeting_overviews: () => overviews,
  start_meeting({ title }) {
    meetingBegun = Date.now();
    setMeeting({ recording: { id: 124, title, microphone: true, system: config.meetings.capture_system_audio, notice: null, marks: [] } });
  },
  set_meeting_title({ title }) {
    meeting.recording.title = title;
  },
  mark_meeting() {
    const at = Date.now() - meetingBegun;
    meeting.recording.marks.push(at);
    return at;
  },
  meeting_so_far: () =>
    Array.from({ length: Math.floor((Date.now() - meetingBegun) / 1000) }, (_, second) => {
      const { microphone, system } = levels(second);
      return [microphone, system];
    }),
  async stop_meeting() {
    const { title } = meeting.recording;
    setMeeting({ recording: null, work: { ...WORK, title, step: "Telling speakers apart", share: 0 } });
    for (const step of ["Telling speakers apart", "Transcribing your side", "Transcribing the others", "Writing notes"]) {
      for (let share = 0; share < 1; share += 0.12) {
        setMeeting({ work: { ...WORK, title, step, share } });
        await pause(90);
      }
    }
    setMeeting({ work: { state: "done", entry_id: 98, notice: null } });
  },
  microphone_status: () => ({ name: "Microphone Array (Realtek)", volume: 0.34, muted: false }),
  start_microphone_test() {
    let time = 0;
    microphoneTest = setInterval(() => {
      time += 0.09;
      const voice = time < 1 ? -64 : -46 + 9 * loudness(time);
      const gain = time < 1 ? 0 : 20 * Math.min(1, (time - 1) / 0.5);
      emit("microphone-test", {
        before_db: voice,
        after_db: voice + (config.audio.boost ? gain : 0),
        boost_db: gain,
        heard: time > 1.2,
      });
    }, 90);
  },
  stop_microphone_test: () => clearInterval(microphoneTest),
  statistics: () => ({ dictations: isNew ? 0 : 214, words: 5120, spoken_ms: 41 * MINUTE, median_wait_ms: 1700 }),
  microphones: () => [{ id: "array", name: "Microphone Array (Realtek)", is_default: true }],
  permissions: () => snapshot().permissions,
  network_report: () => ({ known: true, enforced: true, processes: 9, local: 3, outside: [], errands: [] }),
  unfinished_meetings: () => [],
  default_mode: ({ id }) => originals.find((candidate) => candidate.id === id) ?? null,
  check_shortcut: ({ text }) => text,
  ollama_models: () => ["qwen3.5:2b", "gemma3:4b"],
  export_entry: ({ id, format }) => `C:\\Users\\Ayesha\\AppData\\Local\\Bolo\\exports\\transcript ${id}.${format}`,
  async plan_assistant({ text }) {
    await pause(900);
    if (/delete|hatao|send|bhejo/i.test(text)) {
      return { summary: "", steps: [], answer: null, refusal: "Bolo does not delete or send anything.", asks: false, doubts: [] };
    }
    if (/\btime\b|baje/i.test(text)) {
      return { summary: "", steps: [], answer: "It is 3:07 PM.", refusal: null, asks: false, doubts: [] };
    }
    const agenda = "Agenda for tomorrow's meeting\n\n1. Updates from each person\n2. Open problems\n3. Next steps and owners";
    return {
      summary: "Open Notepad, then write “Agenda for tomorrow's meeting 1. Updates from each person 2. Open problems 3. Next steps and owners”.",
      steps: [
        { action: "open_app", app: "Notepad" },
        { action: "write", text: agenda },
      ],
      answer: null,
      refusal: null,
      asks: !config.assistant.quick_drafts,
      doubts: [],
    };
  },
  async try_mode({ text }) {
    await pause(900);
    return { text: `${text[0].toUpperCase()}${text.slice(1)}.`, notice: null, rewrite_ms: 900 };
  },
  async install_models({ ids }) {
    const wanted = ids.map((id) => models.find((candidate) => candidate.id === id));
    const all = wanted.reduce((total, { missing }) => total + missing, 0);
    let before = 0;
    for (const next of wanted) {
      for (let share = 0; share <= 1; share += 0.02) {
        emit("install", {
          state: "progress",
          wanted: next.id,
          id: next.id,
          name: next.name,
          received: next.bytes * share,
          total: next.bytes,
          bytes_per_second: 9e6,
          all_received: before + next.bytes * share,
          all_total: all,
        });
        await pause(90);
      }
      before += next.missing;
      Object.assign(next, { installed: true, missing: 0 });
      emit("install", { state: "installed", id: next.id });
      await pause(300);
    }
    emit("install", { state: "finished" });
  },
  update_status: () => update,
  release_notes: () => [
    { version: snapshot().version, text: RELEASE.notes },
    { version: "0.5.1", text: "**The assistant does what you say, and your words come out clean.**\n\n- *Ctrl+Space* works every time." },
    { version: "0.5.0", text: "- *Assistant*: hold a second key and tell Bolo what to do, in Roman Urdu or English." },
  ],
  async look_for_update() {
    const show = (change) => emit("update", (update = { ...update, ...change }));
    show({ state: "looking" });
    await pause(900);
    for (let share = 0; share < 1; share += 0.1) {
      show({ state: "fetching", share, release: RELEASE, looked_ms: Date.now() });
      await pause(150);
    }
    show({ state: "ready" });
  },
  async answer_update({ answer }) {
    if (answer !== "install") {
      return;
    }
    emit("update", (update = { ...update, state: "installing" }));
    await pause(2500);
    emit("update", (update = { ...update, state: "ready" }));
    if (scene === "stuck") {
      throw "The files in D:\\Bolo could not be replaced: Access is denied.";
    }
  },
};

export async function call(command, parameters) {
  return structuredClone(await commands[command]?.(parameters));
}

/** Three tones that sound like nobody in particular, as long as the meeting. */
export function recordingAddress() {
  const rate = 8000;
  const samples = Math.round((MEETING_MS / 1000) * rate);
  const file = new Uint8Array(44 + samples);
  const view = new DataView(file.buffer);
  const word = (at, letters) => [...letters].forEach((letter, index) => (file[at + index] = letter.charCodeAt(0)));
  word(0, "RIFF");
  view.setUint32(4, 36 + samples, true);
  word(8, "WAVEfmt ");
  view.setUint32(16, 16, true);
  view.setUint16(20, 1, true);
  view.setUint16(22, 1, true);
  view.setUint32(24, rate, true);
  view.setUint32(28, rate, true);
  view.setUint16(32, 1, true);
  view.setUint16(34, 8, true);
  word(36, "data");
  view.setUint32(40, samples, true);
  file.fill(128, 44);
  const tones = { Me: 220, Bilal: 165, Sara: 277 };
  for (const { speaker, start_ms, end_ms } of segments) {
    const tone = tones[speaker] ?? 196;
    for (let index = Math.round((start_ms / 1000) * rate); index < (end_ms / 1000) * rate; index += 1) {
      const swell = 0.5 + 0.5 * Math.sin((index / rate) * 26);
      file[44 + index] = 128 + 14 * swell * Math.sin((2 * Math.PI * tone * index) / rate);
    }
  }
  return URL.createObjectURL(new Blob([file], { type: "audio/wav" }));
}

setTimeout(() => {
  if (scene === "recording" || scene === "quiet") {
    record();
    if (!options.has("hold")) {
      setTimeout(finish, 6000);
    }
  } else if (scene === "question") {
    stage(
      "confirming",
      "Open Notepad, then write “Agenda for tomorrow's meeting 1. Updates from each person 2. Open problems 3. Next steps and owners”. Tap the key again to do it, or Esc.",
      "Assistant",
    );
  } else if (scene === "failed") {
    stage("failed", "The microphone sends no sound at all. Check its mute key, or choose another one in Settings.");
  }
}, 200);
