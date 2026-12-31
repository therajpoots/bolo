# tinyasr

The speech recognition library of Telegram's
[TinyASR](https://huggingface.co/TelegramMessenger/TinyASR), copied unchanged
from [dkaraush/tinyasr](https://github.com/dkaraush/tinyasr) at commit
`c2e03f26442ab2e4b9e14c3919a85eede2f86d84`, the first one under the Apache License 2.0
(see `LICENSE`). Only `src/` is here: the upstream repository also holds every
model, about 2 GB, which Cargo would download with a git dependency. The
version on crates.io is older and was published under the GPL.

Bolo downloads the models themselves from Hugging Face, pinned to a revision and
checked against their SHA-256 like every other model (`crates/bolo-core/src/catalog.rs`).

`Cargo.toml` differs from upstream: only an rlib is built, the release
profile is Bolo's, and fields it never reads do not warn. Formatting is left as upstream wrote it (`rustfmt.toml`).

To update, copy `src/` and `LICENSE` from a newer commit, note it above, and
run the TinyASR models in `tests/models.ps1`.
