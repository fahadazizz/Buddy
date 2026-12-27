//! `buddy`: the Buddy desktop assistant. Without a command it runs: the bar,
//! the voice and the brain (buddy-mind).
#![forbid(unsafe_code)]

mod brain;
mod hub;
mod keys;
mod learning;
mod logging;
mod see;
mod transcript;
mod trying;
mod watch;

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;

use anyhow::{Context, bail};
use buddy_core::config::DEFAULT_TOML;
use buddy_core::{Config, ConfigError, StopReason, Supervisor};
use buddy_win::{HotkeyError, HotkeyThread, InstanceError, SingleInstance};
use clap::{Parser, Subcommand};

#[derive(Debug, Parser)]
#[command(
    name = "buddy",
    version,
    about = "A voice-first desktop assistant for Windows"
)]
struct Cli {
    /// Settings file [default: %APPDATA%\Buddy\buddy.toml]
    #[arg(long, global = true, value_name = "FILE")]
    config: Option<PathBuf>,
    /// Log folder [default: %LOCALAPPDATA%\Buddy\logs]
    #[arg(long, global = true, value_name = "DIR")]
    log_dir: Option<PathBuf>,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Run Buddy (the default).
    Run {
        /// Started without a console: say what goes wrong in a window.
        #[arg(long, hide = true)]
        no_console: bool,
    },
    /// Write a commented buddy.toml with the default settings.
    InitConfig {
        /// Replace an existing file.
        #[arg(long)]
        force: bool,
    },
    /// Check buddy.toml and exit.
    CheckConfig,
    /// Look at the screen once and save what Buddy sees: the screenshot, the
    /// numbered controls and the text it would give a model.
    See {
        /// Folder for screen.png, marks.png, observation.json and elements.txt.
        #[arg(long, value_name = "DIR", default_value = "buddy-see")]
        out: PathBuf,
        /// Seconds to wait first, so you can switch to the window to check.
        #[arg(long, default_value_t = 3.0)]
        delay: f32,
        /// Skip text recognition.
        #[arg(long)]
        no_ocr: bool,
    },
    /// Store, check or remove an API key (kept in Windows Credential Manager).
    Key {
        #[command(subcommand)]
        action: KeyAction,
    },
    /// Tests: types each request to the brain without mouse, keyboard, windows
    /// or sound.
    #[command(hide = true)]
    LearnTry {
        /// Where its notes are kept.
        notes: PathBuf,
        requests: Vec<String>,
    },
    /// Tests: speaks each request to the brain with a computer voice,
    /// silently. It uses this PC's mouse and keyboard.
    #[command(hide = true)]
    Try {
        /// Where the pictures it saw are kept.
        folder: PathBuf,
        /// "+3 text" is said 3 seconds after the one before it began.
        requests: Vec<String>,
    },
}

#[derive(Debug, Subcommand)]
enum KeyAction {
    /// Type the key once (hidden); it is stored for this Windows user.
    Set { service: keys::Service },
    /// Say whether a key is stored (never shows it).
    Status { service: keys::Service },
    /// Remove the stored key.
    Delete { service: keys::Service },
}

/// Distinct exit codes so scripts can tell failures apart.
mod exit {
    pub const BAD_CONFIG: u8 = 2;
    pub const NO_DPI: u8 = 3;
    pub const ALREADY_RUNNING: u8 = 4;
    pub const HOTKEY: u8 = 5;
    pub const OTHER: u8 = 1;
}

fn known_folder(var: &str, tail: &[&str]) -> anyhow::Result<PathBuf> {
    let base = std::env::var_os(var).with_context(|| format!("%{var}% is not set"))?;
    Ok(tail.iter().fold(PathBuf::from(base), |p, t| p.join(t)))
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let config_path = match cli
        .config
        .clone()
        .map_or_else(|| known_folder("APPDATA", &["Buddy", "buddy.toml"]), Ok)
    {
        Ok(p) => p,
        Err(e) => return fail(exit::OTHER, &e),
    };
    match cli.command.unwrap_or(Command::Run { no_console: false }) {
        Command::InitConfig { force } => init_config(&config_path, force),
        Command::CheckConfig => match Config::load(&config_path) {
            Ok(c) => {
                println!(
                    "{} is valid. Stop: {}",
                    config_path.display(),
                    c.hotkeys.stop
                );
                ExitCode::SUCCESS
            }
            Err(e) => fail(exit::BAD_CONFIG, &e),
        },
        Command::See { out, delay, no_ocr } => {
            let delay = std::time::Duration::from_secs_f32(delay.clamp(0.0, 60.0));
            // Private windows stay black in what is saved, so a broken
            // settings file stops here rather than dropping the person's list.
            let private = match Config::load(&config_path) {
                Ok(c) => c.privacy.private,
                Err(ConfigError::NotFound(_)) => Vec::new(),
                Err(e) => return fail(exit::BAD_CONFIG, &e),
            };
            match see::see(&out, delay, !no_ocr, &private) {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => fail(exit::OTHER, &format!("{e:#}")),
            }
        }
        Command::Key { action } => match action {
            KeyAction::Set { service } => keys::key_set(service),
            KeyAction::Status { service } => keys::key_status(service),
            KeyAction::Delete { service } => keys::key_delete(service),
        },
        Command::LearnTry { notes, requests } => {
            let config = Config::default();
            let key = match buddy_win::secret::load("gemini") {
                Ok(Some(k)) => k,
                Ok(None) => return fail(exit::OTHER, &"no Gemini key is stored"),
                Err(e) => return fail(exit::OTHER, &e),
            };
            match learning::run(&config, key.expose(), notes, &requests) {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => fail(exit::OTHER, &e),
            }
        }
        Command::Try { folder, requests } => {
            let config = match Config::load(&config_path) {
                Ok(c) => c,
                Err(ConfigError::NotFound(_)) => Config::default(),
                Err(e) => return fail(exit::BAD_CONFIG, &e),
            };
            // Two of them would fight over the mouse.
            let _instance = match SingleInstance::acquire() {
                Ok(i) => i,
                Err(e) => return fail(exit::ALREADY_RUNNING, &e),
            };
            hub::in_force(&config);
            let _logging = match logging::init(config.log.level, &folder) {
                Ok(l) => l,
                Err(e) => return fail(exit::OTHER, &format!("{e:#}")),
            };
            let key = match buddy_win::secret::load("gemini") {
                Ok(Some(k)) => k,
                Ok(None) => return fail(exit::OTHER, &"no Gemini key is stored"),
                Err(e) => return fail(exit::OTHER, &e),
            };
            match trying::run(&config, key.expose(), folder, &requests) {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => fail(exit::OTHER, &e),
            }
        }
        Command::Run { no_console } => {
            let log_dir = match cli
                .log_dir
                .map_or_else(|| known_folder("LOCALAPPDATA", &["Buddy", "logs"]), Ok)
            {
                Ok(p) => p,
                Err(e) => return fail(exit::OTHER, &e),
            };
            run(&config_path, &log_dir, no_console)
        }
    }
}

fn fail(code: u8, e: &dyn std::fmt::Display) -> ExitCode {
    eprintln!("buddy: {e}");
    ExitCode::from(code)
}

fn init_config(path: &Path, force: bool) -> ExitCode {
    let result = (|| -> anyhow::Result<()> {
        if path.exists() && !force {
            bail!(
                "{} already exists (use --force to replace it)",
                path.display()
            );
        }
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
        }
        std::fs::write(path, DEFAULT_TOML).with_context(|| format!("writing {}", path.display()))
    })();
    match result {
        Ok(()) => {
            println!("Wrote {}", path.display());
            ExitCode::SUCCESS
        }
        Err(e) => fail(exit::OTHER, &format!("{e:#}")),
    }
}

fn run(config_path: &Path, log_dir: &Path, no_console: bool) -> ExitCode {
    // Without a console, what stops Buddy from starting is said in a window.
    let tell = |text: &str| {
        if no_console {
            buddy_win::panel::tell(text);
        }
    };
    // Settings first: a broken file stops Buddy before it does anything.
    let (config, from_file) = match Config::load(config_path) {
        Ok(c) => (c, true),
        Err(ConfigError::NotFound(_)) => (Config::default(), false),
        Err(e) => {
            tell(&format!(
                "Buddy's settings file has a mistake in it.\n\n{e}"
            ));
            return fail(exit::BAD_CONFIG, &e);
        }
    };
    let logging = match logging::init(config.log.level, log_dir) {
        Ok(l) => l,
        Err(e) => return fail(exit::OTHER, &format!("{e:#}")),
    };
    tracing::info!(version = env!("CARGO_PKG_VERSION"), logs = %log_dir.display(), "Buddy starting");
    if from_file {
        tracing::info!("settings: {}", config_path.display());
    } else {
        tracing::info!(
            "no {}; using defaults (run `buddy init-config` to create it)",
            config_path.display()
        );
    }

    if !buddy_win::per_monitor_v2() {
        tracing::error!("Per-Monitor-V2 DPI awareness is not active; the manifest is missing");
        return ExitCode::from(exit::NO_DPI);
    }
    tracing::info!("DPI awareness: Per-Monitor-V2");

    let _instance = match SingleInstance::acquire() {
        Ok(i) => i,
        Err(InstanceError::AlreadyRunning) => {
            tracing::error!("Buddy is already running");
            // Starting it again is how a person looks for it.
            buddy_win::panel::open_running();
            return ExitCode::from(exit::ALREADY_RUNNING);
        }
        Err(e) => {
            tracing::error!("{e}");
            return ExitCode::from(exit::OTHER);
        }
    };

    let data = match known_folder("LOCALAPPDATA", &["Buddy"]) {
        Ok(p) => p,
        Err(e) => {
            tracing::error!("{e}");
            return ExitCode::from(exit::OTHER);
        }
    };
    hub::in_force(&config);
    let shared = buddy_ui::Shared::new(hub::first_state(&config));

    let supervisor = Arc::new(Supervisor::new());
    // Every stop ends what the hands are doing, releasing whatever they hold.
    supervisor.on_stop("hands", |_| buddy_win::halt::raise());
    let stopper = hub::Stopper::default();
    let s = stopper.clone();
    supervisor.on_stop("brain", move |_| s.stop());
    let sup = supervisor.clone();
    let hotkey = match HotkeyThread::spawn(config.hotkeys.stop, move |press| {
        // Cancel first; everything else is reporting.
        let stop = sup.stop(StopReason::Hotkey);
        tracing::info!(
            generation = stop.generation,
            queued_ms = press.queued.as_millis(),
            cancel_us = stop.at.duration_since(press.received).as_micros(),
            listeners_us = stop.took.as_micros(),
            "stop"
        );
    }) {
        Ok(h) => h,
        Err(e @ HotkeyError::Taken(_)) => {
            tracing::error!("{e} (edit [hotkeys] stop in {})", config_path.display());
            tell(&format!(
                "Buddy needs a stop key that works, and {e}.\n\nChoose another under [hotkeys] in {}, then start Buddy again.",
                config_path.display()
            ));
            return ExitCode::from(exit::HOTKEY);
        }
        Err(e) => {
            tracing::error!("{e}");
            return ExitCode::from(exit::HOTKEY);
        }
    };

    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => {
            tracing::error!("can't start the async runtime: {e}");
            return ExitCode::from(exit::OTHER);
        }
    };
    runtime.block_on(async {
        // Our own settings folder. With it in place, a buddy.toml created
        // later is picked up without a restart.
        if let Some(dir) = config_path.parent()
            && let Err(e) = std::fs::create_dir_all(dir)
        {
            tracing::warn!("can't create {}: {e}", dir.display());
        }
        let (changed, mut settings) = tokio::sync::mpsc::unbounded_channel();
        let _watcher = match watch::watch(config_path) {
            Ok((watcher, mut changes)) => {
                let path = config_path.to_owned();
                tokio::spawn(async move {
                    while let Some(next) = watch::next_valid(&path, &mut changes).await {
                        if changed.send(next).is_err() {
                            break;
                        }
                    }
                });
                Some(watcher)
            }
            Err(e) => {
                tracing::info!("not watching the settings file ({e}); the bar still changes it");
                None
            }
        };
        let (send, mut commands) = tokio::sync::mpsc::unbounded_channel();
        let bar = buddy_ui::Bar::start(&shared, move |c| {
            let _ = send.send(c);
        })
        .inspect_err(|e| tracing::error!("no bar: {e}"))
        .ok();
        let (mut hub, mut inbox) = hub::Hub::new(
            shared,
            data,
            supervisor.clone(),
            stopper,
            config,
            config_path,
            hotkey,
            logging,
        );
        tracing::info!("ready. Quit from Buddy's bar, or press Ctrl+C in this window");
        let why = tokio::select! {
            why = shutdown_signal() => why,
            () = hub.run(&mut inbox, &mut commands, &mut settings) => "quit on the bar",
        };
        tracing::info!("{why}; stopping");
        supervisor.stop(StopReason::Shutdown);
        drop(bar);
        hub.quit().await;
        tracing::info!("Buddy stopped");
    });
    // Dropping the runtime ends the watcher task, which releases the hotkey.
    runtime.shutdown_timeout(std::time::Duration::from_secs(2));
    ExitCode::SUCCESS
}

/// Resolves when Buddy should exit: Ctrl+C or Ctrl+Break in the console, the
/// console window closing, the user signing out, or Windows shutting down.
/// Windows allows only a few seconds after the last three, so stop is immediate.
async fn shutdown_signal() -> &'static str {
    use tokio::signal::windows;
    let (Ok(mut brk), Ok(mut close), Ok(mut logoff), Ok(mut shutdown)) = (
        windows::ctrl_break(),
        windows::ctrl_close(),
        windows::ctrl_logoff(),
        windows::ctrl_shutdown(),
    ) else {
        tracing::warn!("only Ctrl+C will stop Buddy cleanly");
        let _ = tokio::signal::ctrl_c().await;
        return "Ctrl+C";
    };
    tokio::select! {
        _ = tokio::signal::ctrl_c() => "Ctrl+C",
        _ = brk.recv() => "Ctrl+Break",
        _ = close.recv() => "console closed",
        _ = logoff.recv() => "signing out",
        _ = shutdown.recv() => "Windows is shutting down",
    }
}
