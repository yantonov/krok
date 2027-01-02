use clap::error::{ContextKind, ContextValue, ErrorKind};
use clap::{Parser, Subcommand};

// The commit is baked in by build.rs, so --version names the exact source the
// binary was built from without the version number alone having to be enough.
const VERSION: &str = concat!(env!("CARGO_PKG_VERSION"), " (", env!("GIT_HASH"), ")");

#[derive(Parser)]
#[command(name = "krok", version = VERSION, about = "Git hook manager")]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

const FORCE_HELP: &str = "Allow custom names using ASCII letters, digits, hyphens, underscores and dots. Names cannot start with a hyphen or equal '.' or '..'.";

#[derive(Subcommand)]
pub enum Commands {
    /// Add a command to a hook's job list (installs the hook if needed)
    Add {
        /// Name of the git hook (e.g. pre-commit)
        hook_name: String,
        /// Shell command as one string, e.g. 'cargo test'
        command: String,
        #[arg(short, long, help = FORCE_HELP)]
        force: bool,
    },
    /// Run jobs registered for a hook
    Run {
        /// Name of the git hook (e.g. pre-commit)
        hook_name: String,
        /// Arguments passed by git to the hook
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Restore the wrapper script for a hook that has been replaced or removed
    Recover {
        /// Name of the git hook (e.g. pre-commit)
        hook_name: String,
        #[arg(short, long, help = FORCE_HELP)]
        force: bool,
    },
    /// Inspect or modify the krok config file
    Config {
        #[command(subcommand)]
        action: ConfigAction,
    },
}

#[derive(Subcommand)]
pub enum ConfigAction {
    /// Print the config file to stdout
    Show,
    /// Open the config file in the git editor
    Edit,
    /// Print the path to the config file
    Path,
}

pub fn parse() -> Commands {
    let cli = Cli::try_parse().unwrap_or_else(|mut error| {
        if error.kind() == ErrorKind::UnknownArgument
            && std::env::args_os().nth(1).as_deref() == Some("add".as_ref())
            && matches!(error.get(ContextKind::InvalidArg), Some(ContextValue::String(arg)) if !arg.starts_with('-'))
        {
            error.insert(
                ContextKind::Suggested,
                ContextValue::StyledStrs(vec!["quote the entire command, e.g. krok add pre-commit 'cargo test'".into()]),
            );
        }
        error.exit()
    });
    cli.command
}
