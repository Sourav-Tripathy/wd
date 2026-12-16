//! Entry point. Parses argv. Routes to daemon mode or CLI mode. No business logic.

mod cli;
mod config;
mod daemon;
mod doctor;
mod health;
mod hotkey;
mod lookup;
mod popup;
mod prompt;
mod selection;
mod types;
mod wiktionary;
mod wordnet;

use clap::Parser;
use config::Config;

/// wd — a lightweight word-lookup daemon and CLI tool for Linux.
#[derive(Parser, Debug)]
#[command(
    name = "wd",
    version,
    about = "Look up the meaning of a word",
    long_about = "wd is a lightweight word-lookup daemon and CLI tool for Linux.\n\n\
                   CLI mode:    wd <word>\n\
                   Daemon mode: wd daemon   (or: wd --daemon)\n\
                   Diagnostics: wd doctor [--watch 15]\n\
                   Literal word: wd --word doctor"
)]
struct Args {
    /// Run as a background daemon (watches PDF selections, responds to hotkeys).
    #[arg(long)]
    daemon: bool,

    /// Open a confirmation window via the running daemon (desktop shortcut).
    #[arg(long,conflicts_with_all=["word","literal","daemon","watch"])]
    lookup_selection: bool,

    /// Print a second doctor snapshot after 1 to 300 seconds.
    #[arg(long, value_name = "SECONDS", value_parser = clap::value_parser!(u64).range(1..=300))]
    watch: Option<u64>,

    /// Look up a reserved word such as doctor or daemon literally.
    #[arg(long = "word", conflicts_with_all = ["word", "daemon", "watch"])]
    literal: Option<String>,

    /// The word to look up (CLI mode).
    #[arg(value_name = "WORD")]
    word: Option<String>,
}

fn main() {
    // Initialise logging
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn"))
        .format_timestamp(None)
        .init();

    let args = Args::parse();
    if args.lookup_selection {
        if prompt::request().is_err() {
            eprintln!("Cannot reach the lookup window. Check wd doctor and start wd --daemon.");
            std::process::exit(1);
        }
        return;
    }
    if args.word.as_deref() == Some("doctor") && !args.daemon {
        doctor::run(args.watch);
        return;
    }
    if args.watch.is_some() {
        eprintln!("Use wd doctor --watch SECONDS");
        std::process::exit(2);
    }
    let config = Config::load();

    // Support both `wd --daemon` and `wd daemon` (intuitive subcommand style)
    let start_daemon = args.daemon || args.word.as_deref() == Some("daemon");

    if start_daemon {
        // Daemon mode
        daemon::run(&config);
    } else if let Some(word) = args.word.or(args.literal) {
        // CLI mode
        if cli::run(&word, &config).is_err() {
            std::process::exit(1);
        }
    } else {
        // No arguments: print help
        use clap::CommandFactory;
        Args::command().print_help().ok();
        println!();
        std::process::exit(1);
    }
}
