use clap::Parser;

/// CLI interface for config manager daemon
#[derive(Parser, Debug, Clone, PartialEq, Eq)]
#[command(author, version, about)]
pub struct CliArgs {
    /// load resources from file
    #[arg(short, long, value_name = "filename")]
    pub load: Option<String>,

    /// preprocessor to use [/usr/bin/cpp]
    #[arg(long, value_name = "filename")]
    pub cpp: Option<String>,

    /// do not use a preprocessor
    #[arg(long)]
    pub nocpp: bool,

    pub filename: Option<String>,

    #[arg(long, short)]
    pub debug: bool,

    #[arg(long, short)]
    pub verbose: bool,
}
