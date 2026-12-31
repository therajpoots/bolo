//! `bolo-cli`: everything Bolo does, without the window.

mod doctor;
mod smoke;

use std::io::{IsTerminal as _, Write as _};
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use anyhow::{anyhow, bail, Context, Result};
use bolo_core::assistant;
use bolo_core::catalog::{self, Component, Role};
use bolo_core::export::{self, Format};
use bolo_core::hardware::Hardware;
use bolo_core::history::History;
use bolo_core::update::{self, Packaging};
use bolo_core::{gguf_check, news, prompt, rewrite, Config, Paths};
use bolo_platform::{package, Desktop};
use bolo_runtime::assistant::decide;
use bolo_runtime::batch::{Batch, Control};
use bolo_runtime::language::LanguageService;
use bolo_runtime::setup::{self, Item};
use bolo_runtime::{files, launcher, Launcher};
use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(
    name = "bolo-cli",
    version,
    about = "Offline dictation for Roman Urdu and English"
)]
struct Arguments {
    /// Folder for models, settings and history (default: the app's own).
    #[arg(long, global = true, value_name = "FOLDER")]
    data: Option<PathBuf>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Check hardware, permissions, engines and models.
    Doctor,
    /// Download the engines and models that suit this computer.
    Setup {
        /// Speech model id; see `bolo-cli models`.
        #[arg(long)]
        speech: Option<String>,
        /// Language model id, or "none" to skip rewriting.
        #[arg(long)]
        llm: Option<String>,
        /// Only use models whose licence allows commercial work.
        #[arg(long)]
        commercial: bool,
        /// Show what would be downloaded and stop.
        #[arg(long)]
        dry_run: bool,
    },
    /// List models, or install, remove or verify one.
    Models {
        #[arg(long, value_name = "ID")]
        install: Option<String>,
        #[arg(long, value_name = "ID")]
        remove: Option<String>,
        /// Compare every installed file with its published checksum.
        #[arg(long)]
        verify: bool,
    },
    /// Transcribe audio or video files.
    Transcribe {
        #[arg(required = true)]
        files: Vec<PathBuf>,
        /// Any of txt, md, srt and json, separated by commas.
        #[arg(long, default_value = "txt")]
        format: String,
        /// Where to put the transcripts (default: next to each file).
        #[arg(long)]
        out: Option<PathBuf>,
        /// Print the text instead of writing files.
        #[arg(long)]
        print: bool,
    },
    /// Run text through a mode, as if it had been dictated.
    Rewrite {
        #[arg(long, default_value = "clean")]
        mode: String,
        #[arg(long)]
        context: Option<String>,
        #[arg(required = true)]
        text: Vec<String>,
    },
    /// Show what the assistant would do about a command. Nothing is opened or
    /// written.
    Assist {
        #[arg(required = true)]
        text: Vec<String>,
    },
    /// Test the real thing: microphone, speech, fallback, insertion, privacy.
    Smoke {
        /// mic, speech, fallback, insert, dictation, assistant, meeting or privacy.
        /// Default: all.
        tests: Vec<String>,
        /// A recording to use instead of the bundled one.
        #[arg(long)]
        audio: Option<PathBuf>,
    },
    /// Look for a new version of Bolo, show what is new and install it.
    Update {
        /// Only say whether there is one.
        #[arg(long)]
        check: bool,
        /// Install it without asking.
        #[arg(long)]
        yes: bool,
    },
    /// What is new in this version, or in every one. Needs no internet.
    News {
        /// Every version, the newest first.
        #[arg(long)]
        all: bool,
    },
    /// Print the JSON Schema of the settings file.
    Schema {
        /// Write it to a file instead.
        #[arg(long)]
        out: Option<PathBuf>,
    },
}

fn main() {
    if launcher::run_as_helper() {
        return;
    }
    if let Some(result) = package::run_as_installer() {
        std::process::exit(result);
    }
    let arguments = Arguments::parse();
    let paths = arguments
        .data
        .clone()
        .map_or_else(|| Paths::discover(package::data_folder()), Paths::at);
    let downloads = matches!(
        &arguments.command,
        Command::Setup { .. } | Command::Models { install: Some(_), .. } | Command::Update { .. }
    );
    if !downloads {
        let network = Config::load(&paths.config()).config.network;
        bolo_platform::desktop().close_network(!network.allow_lan);
    }
    let result = match arguments.command {
        Command::Doctor => doctor::run(&paths),
        Command::Setup {
            speech,
            llm,
            commercial,
            dry_run,
        } => run_setup(&paths, speech, llm, commercial, dry_run),
        Command::Models {
            install,
            remove,
            verify,
        } => models(&paths, install, remove, verify),
        Command::Transcribe {
            files,
            format,
            out,
            print,
        } => transcribe(&paths, &files, &format, out, print),
        Command::Rewrite { mode, context, text } => {
            rewrite_text(&paths, &mode, context.as_deref(), &text.join(" "))
        }
        Command::Assist { text } => assist(&paths, &text.join(" ")),
        Command::Smoke { tests, audio } => smoke::run(&paths, &tests, audio),
        Command::Update { check, yes } => update_bolo(&paths, check, yes),
        Command::News { all } => print_news(all),
        Command::Schema { out } => schema(out),
    };
    if let Err(error) = result {
        eprintln!("\n{error:#}");
        std::process::exit(1);
    }
}

pub fn detect(paths: &Paths, launcher: &Launcher) -> Hardware {
    let devices = catalog::engine(Component::Speech)
        .filter(|engine| engine.installed(paths).is_some())
        .map(|engine| launcher.devices(&engine.folder(paths)))
        .unwrap_or_default();
    Hardware::detect(paths.root(), &devices)
}

fn megabytes(bytes: u64) -> String {
    format!("{:.0} MB", bytes as f64 / 1e6)
}

fn print_news(all: bool) -> Result<()> {
    let version = env!("CARGO_PKG_VERSION");
    let shown: Vec<_> = news::all()
        .into_iter()
        .filter(|news| all || news.version == version)
        .collect();
    if shown.is_empty() {
        bail!("Nothing is written about version {version}.");
    }
    for news in shown {
        println!("Bolo {}\n\n{}\n", news.version, news.text);
    }
    Ok(())
}

fn schema(out: Option<PathBuf>) -> Result<()> {
    let schema = serde_json::to_string_pretty(&Config::json_schema())? + "\n";
    match out {
        Some(file) => std::fs::write(file, schema)?,
        None => print!("{schema}"),
    }
    Ok(())
}

fn install(paths: &Paths, items: &[Item]) -> Result<()> {
    let is_terminal = std::io::stdout().is_terminal();
    let mut current = "";
    setup::install(items, paths, &AtomicBool::new(false), |progress| {
        let is_next = current != progress.id;
        if is_next && !current.is_empty() && is_terminal {
            println!();
        }
        current = progress.id;
        if !is_terminal {
            // A log gets one line per file instead of a moving bar.
            if is_next {
                println!("  {} ({})", progress.name, megabytes(progress.total));
            }
            return;
        }
        let left = progress.total - progress.received.min(progress.total);
        let remaining = match progress.bytes_per_second {
            0 => String::new(),
            speed => format!("{}:{:02} left", left / speed / 60, left / speed % 60),
        };
        print!(
            "\r  {:<44} {:>5.1}%  {:>5.1} MB/s  {remaining:<12}",
            progress.name,
            progress.received as f64 / progress.total.max(1) as f64 * 100.0,
            progress.bytes_per_second as f64 / 1e6,
        );
        let _ = std::io::stdout().flush();
    })?;
    if !current.is_empty() && is_terminal {
        println!();
    }
    Ok(())
}

fn run_setup(
    paths: &Paths,
    speech: Option<String>,
    llm: Option<String>,
    commercial: bool,
    dry_run: bool,
) -> Result<()> {
    let launcher = Launcher::this_program()?;
    let hardware = detect(paths, &launcher);
    let recommended = hardware.recommend();
    println!("{} · {} · {}", hardware.os, hardware.cpu, recommended.reason);
    println!("Files go to {}\n", paths.root().display());

    let speech = speech.unwrap_or_else(|| {
        if commercial && recommended.speech_model == catalog::SPEECH_DEFAULT {
            catalog::SPEECH_COMMERCIAL.into()
        } else {
            recommended.speech_model.into()
        }
    });
    let speech_spec = catalog::find(&speech)
        .filter(|spec| spec.role == Role::Speech)
        .ok_or_else(|| anyhow!("\"{speech}\" is not a speech model. See: bolo-cli models"))?;
    if commercial && !speech_spec.commercial_use {
        bail!(
            "{} may only be used for non-commercial purposes.",
            speech_spec.name
        );
    }
    let llm = llm.unwrap_or_else(|| recommended.language_model.into());
    let llm = (llm != "none").then_some(llm.as_str());

    let items = setup::plan(Some(&speech), llm)?;
    let mut total = 0;
    for item in &items {
        let installed = item.is_installed(paths);
        total += if installed { 0 } else { item.bytes() };
        println!(
            "  {:<44} {:>9}  {}",
            item.name(),
            megabytes(item.bytes()),
            if installed { "installed" } else { "to download" }
        );
    }
    if !speech_spec.commercial_use {
        println!(
            "\n{} is for personal and non-commercial use ({}).\nFor work, run: bolo-cli setup --commercial",
            speech_spec.name, speech_spec.license_url
        );
    }
    println!("\nTo download: {}", megabytes(total));
    if dry_run {
        return Ok(());
    }
    install(paths, &items)?;
    // Remember explicit choices; otherwise the best installed model is used.
    let mut config = Config::load(&paths.config()).config;
    config.speech.model = speech;
    config.llm.model = llm.unwrap_or_default().to_owned();
    config.save(&paths.config())?;
    println!("Ready. Everything from here on works offline.");
    Ok(())
}

fn models(paths: &Paths, install_id: Option<String>, remove: Option<String>, verify: bool) -> Result<()> {
    if let Some(id) = install_id {
        let item = Item::find(&id).ok_or_else(|| anyhow!("There is no model called \"{id}\"."))?;
        return install(paths, &setup::with_requirements(item)?);
    }
    if let Some(id) = remove {
        let spec = catalog::find(&id).ok_or_else(|| anyhow!("There is no model called \"{id}\"."))?;
        std::fs::remove_file(spec.path(paths)).with_context(|| format!("{} is not installed", spec.name))?;
        println!("Removed {}.", spec.name);
        return Ok(());
    }
    let mut damaged = 0;
    for role in [Role::Speech, Role::Language, Role::Voice, Role::Speakers] {
        println!(
            "\n{}",
            match role {
                Role::Speech => "Speech",
                Role::Language => "Language",
                Role::Voice => "Voice detection",
                Role::Speakers => "Speakers",
            }
        );
        for spec in catalog::MODELS.iter().filter(|spec| spec.role == role) {
            let state = if !spec.is_installed(paths) {
                "".into()
            } else if verify {
                let intact = gguf_check::matches(&spec.path(paths), spec.sha256)?;
                damaged += usize::from(!intact);
                if intact {
                    "installed, verified".into()
                } else {
                    "DAMAGED".to_owned()
                }
            } else {
                "installed".into()
            };
            println!(
                "  {:<22} {:>8}  {:<20} {}",
                spec.id,
                megabytes(spec.bytes),
                state,
                spec.summary
            );
            println!("  {:<22} {:>8}  {}", "", "", spec.license);
        }
    }
    if damaged > 0 {
        bail!("{damaged} file(s) are damaged. Remove and install them again.");
    }
    Ok(())
}

fn update_bolo(paths: &Paths, check: bool, yes: bool) -> Result<()> {
    if !update::is_supported() {
        bail!("There are only releases for Windows. Build the newest version from source.");
    }
    let is_package = package::is_package();
    let packaging = if is_package {
        Packaging::Msix
    } else {
        Packaging::Files
    };
    let Some(release) = update::look(packaging)? else {
        println!("Bolo {} is the newest version.", update::current());
        return Ok(());
    };
    println!(
        "Bolo {} is available. You have {}.\n\n{}\n",
        release.version,
        update::current(),
        release.notes
    );
    if check {
        return Ok(());
    }
    if !yes {
        print!("Install it now? [y/N] ");
        std::io::stdout().flush()?;
        let mut answer = String::new();
        std::io::stdin().read_line(&mut answer)?;
        if !matches!(answer.trim().to_lowercase().as_str(), "y" | "yes") {
            return Ok(());
        }
    }
    let file = update::fetch(&release, paths, &AtomicBool::new(false), |_| {})?;
    if is_package {
        println!("Windows installs it now and closes Bolo for that. Start Bolo again afterwards.");
        package::install(&file, None)?;
    } else {
        let program = std::env::current_exe()?;
        let folder = program.parent().context("Bolo does not know its own folder")?;
        update::replace_files(&file, folder)?;
        println!("Installed. If Bolo is running, quit it and start it again.");
    }
    Ok(())
}

fn transcribe(
    paths: &Paths,
    inputs: &[PathBuf],
    formats: &str,
    out: Option<PathBuf>,
    print: bool,
) -> Result<()> {
    let formats: Vec<Format> = formats
        .split(',')
        .map(|name| Format::parse(name.trim()).ok_or_else(|| anyhow!("Unknown format \"{name}\"")))
        .collect::<Result<_>>()?;
    let launcher = Launcher::this_program()?;
    let config = Config::load(&paths.config()).config;
    let hardware = detect(paths, &launcher);
    let control = Control::default();
    eprintln!("Loading the speech model…");
    let mut batch = Batch::start(&launcher, paths, &config, &hardware, &control)?;
    eprintln!("{} on {}", batch.model_name(), batch.device);
    let mut history = History::open(&paths.history())?;
    for input in inputs {
        let name = input.display().to_string();
        let result = batch.transcribe_file(input, &control, |share, _| {
            eprint!("\r{name}  {:>3.0}%", share * 100.0);
        })?;
        eprintln!(
            "\r{name}  done: {:.0} s of audio in {:.1} s",
            result.duration_ms as f64 / 1e3,
            result.compute_ms as f64 / 1e3
        );
        let entry = files::file_entry(input, batch.model_name(), &result);
        history.add(&entry, &result.segments)?;
        if print {
            println!("{}", export::render(&entry, &result.segments, formats[0]));
            continue;
        }
        let folder = out
            .clone()
            .or_else(|| input.parent().map(PathBuf::from))
            .unwrap_or_default();
        std::fs::create_dir_all(&folder)?;
        let stem = input
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        for format in &formats {
            let target = folder.join(format!("{stem}.{}", format.extension()));
            std::fs::write(&target, export::render(&entry, &result.segments, *format))?;
            println!("{}", target.display());
        }
    }
    Ok(())
}

fn assist(paths: &Paths, text: &str) -> Result<()> {
    let launcher = Launcher::this_program()?;
    let config = Config::load(&paths.config()).config;
    let hardware = detect(paths, &launcher);
    let desktop: Arc<dyn Desktop> = Arc::new(bolo_platform::desktop());
    let language = LanguageService::new(launcher, paths.clone(), Arc::clone(&desktop), hardware, |_| {});
    let patience = std::time::Duration::from_secs(120);
    let begun = std::time::Instant::now();
    let front = desktop.foreground_app();
    let plan = decide(desktop.as_ref(), front.as_ref(), text, || {
        language.configure(&config.llm, &config.network, config.speech.go_first);
        language.prepare(assistant::preamble());
        let _hold = language.hold(true);
        let client = language.client(patience).map_err(|problem| problem.to_string())?;
        assistant::plan(&client, text, patience)
    });
    language.stop();
    let plan = plan.map_err(|problem| anyhow!("{problem}"))?;
    println!("{}", serde_json::to_string(&plan)?);
    eprintln!(
        "{} [{} ms]",
        plan.answer
            .clone()
            .or_else(|| plan.refusal.clone())
            .unwrap_or_else(|| assistant::describe(&plan)),
        begun.elapsed().as_millis()
    );
    Ok(())
}

fn rewrite_text(paths: &Paths, mode: &str, context: Option<&str>, text: &str) -> Result<()> {
    let launcher = Launcher::this_program()?;
    let config = Config::load(&paths.config()).config;
    let mode = config
        .mode(mode)
        .ok_or_else(|| anyhow!("There is no mode called \"{mode}\"."))?
        .clone();
    let hardware = detect(paths, &launcher);
    let desktop: Arc<dyn Desktop> = Arc::new(bolo_platform::desktop());
    let language = LanguageService::new(launcher, paths.clone(), desktop, hardware, |_| {});
    language.configure(&config.llm, &config.network, config.speech.go_first);
    language.prepare(prompt::preamble(&mode, &config.vocabulary, config.llm.strict));
    let _hold = language.hold(true);
    let client = language.client(std::time::Duration::from_secs(120));
    let outcome = rewrite::finish(
        text,
        context,
        &mode,
        &config.vocabulary,
        &config.llm,
        client.as_ref().map_err(Clone::clone),
    );
    println!("{}", outcome.text);
    match outcome.notice {
        Some(notice) => eprintln!("[{notice}]"),
        None => eprintln!("[{} ms]", outcome.rewrite_ms),
    }
    language.stop();
    Ok(())
}
