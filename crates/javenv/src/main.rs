use clap::Parser;

/// Manage JDK, JRE, Maven and Gradle versions per project.
#[derive(Parser)]
#[command(name = "jv", version, arg_required_else_help = true)]
struct Cli {}

fn main() {
    Cli::parse();
}
