use clap::{Parser, Subcommand, ValueEnum};
use openapi_diff::{compare_files, Severity};
use std::io::{self, Write};
use std::path::PathBuf;
use std::process::ExitCode;

#[derive(Parser)]
#[command(version, about)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Compare a proposed OpenAPI contract against a baseline
    Check {
        before: PathBuf,
        after: PathBuf,
        #[arg(long, value_enum, default_value = "text")]
        format: Format,
    },
}

#[derive(Clone, ValueEnum)]
enum Format {
    Text,
    Json,
}

fn main() -> ExitCode {
    let cli = match Cli::try_parse() {
        Ok(cli) => cli,
        Err(error) => {
            let code = if error.use_stderr() { 2 } else { 0 };
            let _ = error.print();
            return ExitCode::from(code);
        }
    };
    let Command::Check {
        before,
        after,
        format,
    } = cli.command;
    let report = compare_files(&before, &after);
    let mut stdout = io::stdout().lock();
    let result = match format {
        Format::Json => serde_json::to_writer_pretty(&mut stdout, &report)
            .map_err(io::Error::other)
            .and_then(|()| writeln!(stdout)),
        Format::Text => (|| {
            for finding in &report.findings {
                let label = match finding.severity {
                    Severity::Breaking => "BREAKING",
                    Severity::Info => "INFO",
                };
                writeln!(
                    stdout,
                    "{label:<8}  {} {} — {}",
                    finding.method, finding.path, finding.message
                )?;
            }
            if report.exit_code() == 0 {
                writeln!(
                    stdout,
                    "No breaking changes detected by the supported rules"
                )?;
            }
            for diagnostic in &report.diagnostics {
                writeln!(io::stderr().lock(), "{diagnostic}")?;
            }
            Ok(())
        })(),
    };
    if let Err(error) = result.and_then(|()| stdout.flush()) {
        eprintln!("Could not write report: {error}");
        return ExitCode::from(2);
    }
    ExitCode::from(report.exit_code())
}
