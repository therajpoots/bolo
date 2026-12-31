# Licences

Bolo's own code is under the [MIT licence](../LICENSE). Models and engines are not part of this
repository. They are downloaded from their authors when you ask for them, and keep their own terms.

## Models

| Model | Author | Terms | Commercial use |
|---|---|---|---|
| Roman Urdu Turbo (default for speech) | [akhtargharsheen](https://huggingface.co/akhtargharsheen/roman-urdu-asr-whisper-turbo), based on Whisper large-v3-turbo by OpenAI | [use policy](https://huggingface.co/akhtargharsheen/roman-urdu-asr-whisper-turbo/blob/main/USE_POLICY.md) | **No**, personal and non-commercial only |
| Hinglish Apex | [Oriserve](https://huggingface.co/Oriserve/Whisper-Hindi2Hinglish-Apex), converted by [Marquestra](https://huggingface.co/Marquestra/Whisper-Hindi2Hinglish-Apex-GGML) | Apache 2.0 | Yes |
| Hinglish Swift | Oriserve, converted by [strangelab](https://huggingface.co/strangelab/Whisper-Hindi2Hinglish-Swift-GGUF) | Apache 2.0 | Yes |
| Whisper Large v3 Turbo | OpenAI, converted by [handy-computer](https://huggingface.co/handy-computer/whisper-large-v3-turbo-gguf) | MIT | Yes |
| Parakeet TDT 0.6B v3 | NVIDIA, converted by [handy-computer](https://huggingface.co/handy-computer/parakeet-tdt-0.6b-v3-gguf) | CC BY 4.0 | Yes, with attribution |
| TinyASR English, TinyASR Urdu | [Telegram](https://huggingface.co/TelegramMessenger/TinyASR), trained mainly on YODAS v3 (CC BY 3.0) | Apache 2.0 | Yes |
| Qwen3.5 (0.8B, 2B, 4B) | Alibaba Qwen, converted by [Unsloth](https://huggingface.co/unsloth) | Apache 2.0 | Yes |
| Silero VAD | [Silero](https://github.com/snakers4/silero-vad), converted by [handy-computer](https://huggingface.co/handy-computer/silero-vad-v6.2-gguf); as ONNX for TinyASR from [Telegram](https://huggingface.co/TelegramMessenger/TinyASR) | MIT | Yes |
| Nemotron 3 Diarization | NVIDIA, converted by [handy-computer](https://huggingface.co/handy-computer/Nemotron-3-Diarization-gguf) | OpenMDW 1.1 | Yes |

**For work, install with `-Commercial`.** Then only models that allow it are used.

## Engines

| Engine | Terms |
|---|---|
| [transcribe.cpp](https://github.com/handy-computer/transcribe.cpp) 0.6.0 | MIT, with the licences of its parts in the `licenses` folder next to it |
| [llama.cpp](https://github.com/ggml-org/llama.cpp) b13733 | MIT |

## Rust libraries

The programs contain open-source Rust libraries, mainly under MIT and Apache 2.0, among them Tauri,
wry, tao, cpal, symphonia (MPL 2.0), rusqlite with SQLite (public domain), ureq, serde and libopus
(BSD). `cargo tree --workspace` lists them all, `cargo metadata` includes their licences.

[tinyasr](https://github.com/dkaraush/tinyasr), the library that runs the TinyASR models, is part of the
programs too. Its source is in [vendor/tinyasr](../vendor/tinyasr), under the
[Apache License 2.0](../vendor/tinyasr/LICENSE).

## Test recording

See [tests/audio/README.md](../tests/audio/README.md) (CC BY 4.0).
