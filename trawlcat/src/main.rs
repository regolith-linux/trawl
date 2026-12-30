use clap::Parser;
use std::error::Error;
use trawlcat::rescat;

#[derive(Parser)]
#[command(author, version, about, arg_required_else_help = true)]
struct Args {
    /// resource name
    #[arg(required = true, index = 1)]
    name: String,

    /// default value for resource
    #[arg(index = 2)]
    default: Option<String>,
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let args = Args::parse();
    let resource = rescat(&args.name, args.default).await?;
    print!("{resource}");
    Ok(())
}
