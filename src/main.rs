//! Entry point for btrfs-mgr.
//!
//! Startup sequence:
//! 1. `color_eyre::install()` — panic-safe terminal restoration
//! 2. Argument parsing — `--version`, `--help` (and `--internal-op` in Phase 2)
//! 3. `AppConfig::from_env()`
//! 4. btrfs-progs version check
//! 5. `ratatui::init()` → Terminal
//! 6. Create bounded mpsc channel (capacity 64)
//! 7. Create `BtrfsRunner`
//! 8. Create `AppState`
//! 9. Dispatch initial `Command::LoadData`
//! 10. Enter event loop: `tokio::select!` on `EventStream` + channel receiver
//! 11. On exit: `ratatui::restore()`

use std::time::Duration;

use color_eyre::Result;
use crossterm::event::{Event, EventStream, KeyEventKind};
use futures::StreamExt;
use ratatui::DefaultTerminal;
use tokio::sync::mpsc;
use tokio::time;

mod app;
mod btrfs;
mod config;
mod fstab;
mod model;
mod privilege;
mod screens;

use app::{AppState, Command, Message};
use btrfs::{parsers::parse_btrfs_version, BtrfsRunner};
use config::AppConfig;

/// Bounded channel capacity matching the BtrfsRunner constant.
const CHANNEL_CAPACITY: usize = 64;

#[tokio::main]
async fn main() -> Result<()> {
    color_eyre::install()?;

    // --- Argument parsing ---------------------------------------------------
    // Check for --internal-op *before* anything else: it must run without TUI
    // init, as it executes inside the sudo child process (already root).
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a.starts_with("--internal-op")) {
        privilege::PrivilegeGate::handle_internal_op(&args);
        // handle_internal_op() never returns (it calls process::exit).
    }

    // Handle remaining flags. Each recognised flag either exits the process
    // or is validated; unrecognised flags abort with an error.
    for arg in args.iter().skip(1) {
        handle_arg(arg)?;
    }

    // --- Configuration ------------------------------------------------------
    let config = AppConfig::from_env().map_err(|e| color_eyre::eyre::eyre!("{e}"))?;

    // --- btrfs-progs version check ------------------------------------------
    check_btrfs_version(&config).await?;

    // --- TUI init -----------------------------------------------------------
    let mut terminal = ratatui::init();
    let result = run(&config, &mut terminal).await;
    ratatui::restore();
    result
}

/// Run the event loop. Returns when the user quits.
async fn run(config: &AppConfig, terminal: &mut DefaultTerminal) -> Result<()> {
    let (tx, mut rx) = mpsc::channel::<Message>(CHANNEL_CAPACITY);
    let runner = BtrfsRunner::new(tx.clone(), config.clone());

    let mut state = AppState::new(config.clone());

    // Initial data load.
    runner.execute(Command::LoadData);
    state.loading = true;
    state.status_message = Some("Loading filesystem data…".to_owned());

    let tick_duration = Duration::from_millis(config.tick_rate_ms);
    let mut tick_interval = time::interval(tick_duration);
    let mut event_stream = EventStream::new();

    loop {
        // Draw current state.
        terminal.draw(|frame| {
            let area = frame.area();
            screens::render(&state, frame, area);
        })?;

        let should_quit = tokio::select! {
            // Tick — drives spinner animations and periodic refresh.
            _ = tick_interval.tick() => {
                let cmd = app::update(&mut state, Message::Tick);
                execute_command(&runner, cmd)
            }

            // Keyboard / terminal event from crossterm.
            maybe_event = event_stream.next() => {
                match maybe_event {
                    Some(Ok(Event::Key(key))) if key.kind == KeyEventKind::Press => {
                        let cmd = app::update(&mut state, Message::KeyPress(key));
                        execute_command(&runner, cmd)
                    }
                    Some(Ok(Event::Resize(_, _))) => false,
                    Some(Err(e)) => {
                        state.error_message = Some(format!("Terminal error: {e}"));
                        false
                    }
                    None => true, // stream ended
                    _ => false,
                }
            }

            // Results from background btrfs commands.
            Some(msg) = rx.recv() => {
                let cmd = app::update(&mut state, msg);
                execute_command(&runner, cmd)
            }
        };

        if should_quit {
            break;
        }
    }

    Ok(())
}

/// Execute a command returned by `update()`. Returns `true` if the app should quit.
fn execute_command(runner: &BtrfsRunner, cmd: Command) -> bool {
    match cmd {
        Command::Quit => true,
        Command::None => false,
        Command::Batch(cmds) => {
            let mut should_quit = false;
            for c in cmds {
                if execute_command(runner, c) {
                    should_quit = true;
                }
            }
            should_quit
        }
        other => {
            runner.execute(other);
            false
        }
    }
}

/// Check that btrfs-progs is installed and meets the minimum version requirement.
async fn check_btrfs_version(config: &AppConfig) -> Result<()> {
    let output = tokio::process::Command::new("btrfs")
        .arg("--version")
        .output()
        .await;

    match output {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(color_eyre::eyre::eyre!(
                "btrfs-progs not found. Install btrfs-progs (minimum version {}.{}).",
                config.min_btrfs_version.0,
                config.min_btrfs_version.1,
            ));
        }
        Err(e) => {
            return Err(color_eyre::eyre::eyre!(
                "Failed to run btrfs --version: {e}"
            ));
        }
        Ok(output) => {
            let stdout = String::from_utf8_lossy(&output.stdout);
            match parse_btrfs_version(&stdout) {
                Ok((major, minor)) => {
                    let (req_major, req_minor) = config.min_btrfs_version;
                    if major < req_major || (major == req_major && minor < req_minor) {
                        return Err(color_eyre::eyre::eyre!(
                            "btrfs-progs {major}.{minor} is too old. \
                             Minimum required: {req_major}.{req_minor}. \
                             Please upgrade btrfs-progs."
                        ));
                    }
                }
                Err(e) => {
                    // Version string we could not parse — warn but don't abort.
                    eprintln!("Warning: could not parse btrfs version: {e}. Continuing anyway.");
                }
            }
        }
    }

    Ok(())
}

/// Parse and act on a single command-line argument.
///
/// Returns `Ok(())` for arguments that allow the program to continue, or an error
/// for unknown flags. Recognised flags that should terminate the process do so
/// inside this function via `return Ok(())` from `main`.
fn handle_arg(arg: &str) -> Result<()> {
    match arg {
        "--version" => {
            println!("btrfs-mgr {}", env!("CARGO_PKG_VERSION"));
            std::process::exit(0);
        }
        "--help" | "-h" => {
            print_help();
            std::process::exit(0);
        }
        // --internal-op and --internal-fstab are handled before TUI init in main().
        other if other.starts_with("--internal-op") => Ok(()),
        other if other.starts_with("--internal-fstab") => Ok(()),
        other => Err(color_eyre::eyre::eyre!(
            "Unknown argument: {other}\nRun with --help for usage."
        )),
    }
}

fn print_help() {
    println!(
        "btrfs-mgr {} — interactive TUI for btrfs subvolume management

USAGE:
    btrfs-mgr [OPTIONS]

OPTIONS:
    --version    Print version and exit
    --help       Print this help message

ENVIRONMENT:
    BTRFS_MGR_FSTAB_PATH        Path to fstab [default: /etc/fstab]
    BTRFS_MGR_TICK_MS           UI refresh interval ms [default: 250]
    BTRFS_MGR_CMD_TIMEOUT       btrfs command timeout seconds [default: 30]
    BTRFS_MGR_COMPSIZE_TIMEOUT  compsize timeout seconds [default: 120]
    BTRFS_MGR_SCRUB_POLL        Scrub poll interval seconds [default: 2]
    BTRFS_MGR_USER              Override username for chown operations
",
        env!("CARGO_PKG_VERSION")
    );
}
