//! Orchestria: Audiophile Studio System EQ, Mastering Suite & Harvester in pure Rust.

use crossterm::cursor::Show;
use crossterm::event::{DisableBracketedPaste, DisableMouseCapture};
use crossterm::execute;
use crossterm::terminal::{disable_raw_mode, LeaveAlternateScreen};

use orchestria::{driver, dsp, harvest, ui};

const USAGE: &str = "\
Orchestria — Tune your headphones across apps. Play and organize your music from the terminal.

Usage:
  orchestria                              start the TUI
  orchestria doctor [--fix] [--brief]     diagnose installation, PATH, audio & media helpers
  orchestria update                       check & install the latest Orchestria release
  orchestria driver [status|install|install-gui|uninstall|uninstall-gui]
  orchestria feed [--file <path>]         feed raw 48 kHz f32 stereo PCM into the engine
  orchestria stream <url>                 stream an http(s) URL through the engine
  orchestria --rollback                   restore the previous Orchestria binary backup
  orchestria --help | --version";

/// What the process was asked to do.
#[derive(Debug, PartialEq, Eq)]
enum Command {
    Tui,
    #[cfg(unix)]
    SoulseekSession,
    #[cfg(unix)]
    StopSharing,
    Help,
    Version,
    Doctor(Vec<String>),
    Update,
    Rollback,
    Driver(Vec<String>),
    Feed(Vec<String>),
    Stream(Option<String>),
    Unknown(String),
}

/// Maps process arguments (program name first) to a command. Unknown flags are rejected rather than
/// silently starting the TUI.
fn parse_command(args: &[String]) -> Command {
    match args.get(1).map(String::as_str) {
        None | Some("--no-mic") => Command::Tui,
        Some("-h") | Some("--help") | Some("help") => Command::Help,
        Some("-V") | Some("--version") => Command::Version,
        Some("doctor") | Some("--doctor") => Command::Doctor(args[2..].to_vec()),
        Some("update") | Some("--update") => Command::Update,
        Some("--rollback") | Some("rollback") => Command::Rollback,
        #[cfg(unix)]
        Some("--soulseek-session") => Command::SoulseekSession,
        #[cfg(unix)]
        Some("sharing") if args.len() == 3 && args[2] == "stop" => Command::StopSharing,
        Some("driver") => Command::Driver(args[2..].to_vec()),
        Some("feed") => Command::Feed(args[2..].to_vec()),
        Some("stream") => Command::Stream(args.get(2).cloned()),
        Some(other) => Command::Unknown(other.to_string()),
    }
}

/// Restores the terminal before a panic message is printed, so a crash never leaves raw mode on.
/// It also returns system output from a loopback device, so a crash does not leave the Mac silent.
fn install_panic_hook() {
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = disable_raw_mode();
        let _ = execute!(
            std::io::stdout(),
            LeaveAlternateScreen,
            DisableBracketedPaste,
            DisableMouseCapture,
            Show
        );
        harvest::slskd::SlskdClient::stop_managed_daemon();
        dsp::streamer::restore_system_output();
        default_hook(info);
    }));
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().collect();
    let command = parse_command(&args);
    #[cfg(unix)]
    match command {
        Command::SoulseekSession => return Ok(harvest::soulseek::background::run_helper().await?),
        Command::StopSharing => {
            if harvest::soulseek::background::stop()? {
                println!("Background sharing stopped.");
            } else {
                println!("No background sharing session.");
            }
            return Ok(());
        }
        _ => {}
    }

    dsp::streamer::silence_platform_audio_stderr();
    harvest::updater::capture_launch_exe_path();
    install_panic_hook();
    harvest::updater::cleanup_legacy_update_files();
    harvest::bootstrap::ToolResolver::activate_user_tools_path();
    match command {
        #[cfg(unix)]
        Command::StopSharing | Command::SoulseekSession => unreachable!(),
        Command::Help => {
            println!("{USAGE}");
            #[cfg(unix)]
            println!(
                "  orchestria sharing stop                  stop a background Soulseek session"
            );
            return Ok(());
        }
        Command::Version => {
            let sha = harvest::updater::current_build_sha();
            if sha != "unknown" && !sha.is_empty() {
                println!(
                    "orchestria {} ({})",
                    env!("CARGO_PKG_VERSION"),
                    harvest::updater::short_sha(sha)
                );
            } else {
                println!("orchestria {}", env!("CARGO_PKG_VERSION"));
            }
            return Ok(());
        }
        Command::Doctor(rest) => return driver::run_doctor_cli(&rest),
        Command::Update => {
            if let Err(e) = harvest::updater::run_update_cli().await {
                eprintln!("orchestria update failed: {}", e);
                std::process::exit(1);
            }
            return Ok(());
        }
        Command::Rollback => match harvest::updater::run_rollback_cli() {
            Ok(path) => {
                println!(
                    "Restored previous Orchestria binary at {}. Launch `orchestria` to start.",
                    path.display()
                );
                return Ok(());
            }
            Err(e) => {
                eprintln!("orchestria rollback failed: {}", e);
                std::process::exit(1);
            }
        },
        Command::Driver(rest) => return driver::run_driver_cli(&rest),
        Command::Feed(rest) => return dsp::transport::run_feed_cli(&rest),
        Command::Stream(Some(url)) => return dsp::transport::run_stream_cli(&url),
        Command::Stream(None) => {
            eprintln!("Usage: orchestria stream <url>");
            std::process::exit(1);
        }
        Command::Unknown(arg) => {
            eprintln!("orchestria: unknown argument '{arg}'\n\n{USAGE}");
            std::process::exit(2);
        }
        Command::Tui => {}
    }

    // Input capture (the X key) always starts off on launch; `--no-mic` is still accepted and changes nothing.

    let mut app = ui::App::new();
    app.run().await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn no_arguments_starts_the_tui() {
        assert_eq!(parse_command(&args(&["orchestria"])), Command::Tui);
    }

    #[test]
    fn no_mic_flag_still_starts_the_tui() {
        assert_eq!(
            parse_command(&args(&["orchestria", "--no-mic"])),
            Command::Tui
        );
    }

    #[test]
    fn help_and_version_are_recognised() {
        assert_eq!(
            parse_command(&args(&["orchestria", "--help"])),
            Command::Help
        );
        assert_eq!(parse_command(&args(&["orchestria", "-h"])), Command::Help);
        assert_eq!(
            parse_command(&args(&["orchestria", "--version"])),
            Command::Version
        );
        assert_eq!(
            parse_command(&args(&["orchestria", "-V"])),
            Command::Version
        );
        assert_eq!(
            parse_command(&args(&["orchestria", "update"])),
            Command::Update
        );
        assert_eq!(
            parse_command(&args(&["orchestria", "--update"])),
            Command::Update
        );
        assert_eq!(
            parse_command(&args(&["orchestria", "--rollback"])),
            Command::Rollback
        );
        assert_eq!(
            parse_command(&args(&["orchestria", "rollback"])),
            Command::Rollback
        );
    }

    #[test]
    fn unknown_flags_are_rejected_instead_of_starting_the_tui() {
        assert_eq!(
            parse_command(&args(&["orchestria", "--bogus"])),
            Command::Unknown("--bogus".to_string())
        );
    }

    #[cfg(unix)]
    #[test]
    fn sharing_stop_is_an_explicit_command() {
        assert_eq!(
            parse_command(&args(&["orchestria", "sharing", "stop"])),
            Command::StopSharing
        );
        assert!(matches!(
            parse_command(&args(&["orchestria", "sharing", "stop", "extra"])),
            Command::Unknown(_)
        ));
    }

    #[test]
    fn subcommands_keep_their_arguments() {
        assert_eq!(
            parse_command(&args(&["orchestria", "driver", "status"])),
            Command::Driver(args(&["status"]))
        );
        assert_eq!(
            parse_command(&args(&["orchestria", "doctor"])),
            Command::Doctor(args(&[]))
        );
        assert_eq!(
            parse_command(&args(&["orchestria", "doctor", "--fix", "--brief"])),
            Command::Doctor(args(&["--fix", "--brief"]))
        );
        assert_eq!(
            parse_command(&args(&["orchestria", "feed", "--file", "a.raw"])),
            Command::Feed(args(&["--file", "a.raw"]))
        );
        assert_eq!(
            parse_command(&args(&["orchestria", "stream", "https://example.com/x"])),
            Command::Stream(Some("https://example.com/x".to_string()))
        );
        assert_eq!(
            parse_command(&args(&["orchestria", "stream"])),
            Command::Stream(None)
        );
    }
}
