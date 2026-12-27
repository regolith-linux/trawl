use clap::Parser;

#[derive(Parser, Debug, Clone, PartialEq, Eq)]
#[command(author, version, about, arg_required_else_help = true)]
/// Config Manager Client for trawld
pub struct CliArgs {
    /// load resources from file ("-" or no file: stdin)
    #[arg(
        short,
        long,
        num_args = 0..=1,
        conflicts_with = "filename",
        value_name = "filename"
    )]
    pub load: Option<Option<String>>,

    /// merge resources from file & sort ("-" or no file: stdin)
    #[arg(short, long, num_args = 0..=1, value_name = "filename")]
    pub merge: Option<Option<String>>,

    /// preprocessor to use [/usr/bin/cpp]; ignored with --nocpp
    #[arg(long, short)]
    pub cpp: Option<String>,

    /// do not use a preprocessor
    #[arg(long)]
    pub nocpp: bool,

    /// File to load
    pub filename: Option<String>,

    /// edit resources into file
    #[arg(short, long, value_name = "filename")]
    pub edit: Option<String>,

    /// backup suffix for -edit [.bak]
    #[arg(short, long, requires = "edit", value_name = "string")]
    pub backup: Option<String>,

    /// get the content of a resource
    #[arg(short, long, conflicts_with = "query", value_name = "name")]
    pub get: Option<String>,

    /// query resources
    #[arg(short, long, num_args = 0..=1, value_name = "string")]
    pub query: Option<Vec<String>>,

    ///remove resources
    #[arg(long)]
    pub remove: bool,

    #[arg(short = 'I', long)]
    pub include: Vec<String>,

    #[arg(short = 'D', long)]
    pub define: Vec<String>,
}
