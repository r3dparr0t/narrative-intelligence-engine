//! `nie` - starts NIE's local web server and opens the page in the browser
//! (PRODUCT_REQUIREMENTS UI-1, UI-2). Everything is done in the browser; there are only a few
//! options here.

use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

use nie_app::{AppConfig, Workspace};
use nie_server::{open_browser, start, ServerOptions};

const HELP: &str = "\
nie - Narrative Intelligence Engine

Starts the local server and opens the page in your browser.

Options:
  --data-dir <folder>   where NIE keeps its data (default: $NIE_DATA_DIR, or the user data folder)
  --port <number>       listen on this port this time (default: the port saved in the settings)
  --no-browser          do not open the browser; only print the address
  --help                show this text
";

fn default_data_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("NIE_DATA_DIR").filter(|v| !v.is_empty()) {
        return PathBuf::from(dir);
    }
    if let Some(dir) = std::env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()) {
        return PathBuf::from(dir).join("nie");
    }
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."));
    home.join(".local").join("share").join("nie")
}

struct Args {
    data_dir: PathBuf,
    port: Option<u16>,
    open_browser: bool,
}

fn parse_args() -> Result<Option<Args>, String> {
    let mut args = Args {
        data_dir: default_data_dir(),
        port: None,
        open_browser: true,
    };
    let mut iterator = std::env::args().skip(1);
    while let Some(argument) = iterator.next() {
        match argument.as_str() {
            "--help" | "-h" => return Ok(None),
            "--no-browser" => args.open_browser = false,
            "--data-dir" => {
                args.data_dir = PathBuf::from(iterator.next().ok_or("--data-dir needs a folder")?);
            }
            "--port" => {
                let text = iterator.next().ok_or("--port needs a number")?;
                args.port = Some(text.parse().map_err(|_| format!("`{text}` is not a port number"))?);
            }
            other => return Err(format!("unknown option `{other}` (try --help)")),
        }
    }
    Ok(Some(args))
}

#[tokio::main]
async fn main() -> ExitCode {
    let args = match parse_args() {
        Ok(Some(args)) => args,
        Ok(None) => {
            print!("{HELP}");
            return ExitCode::SUCCESS;
        }
        Err(message) => {
            eprintln!("nie: {message}");
            return ExitCode::from(2);
        }
    };
    let workspace = match Workspace::open(AppConfig::new(args.data_dir.clone())) {
        Ok(workspace) => Arc::new(workspace),
        Err(error) => {
            eprintln!("nie: cannot open {}: {error}", args.data_dir.display());
            return ExitCode::FAILURE;
        }
    };
    if let Some(warning) = workspace.warning() {
        eprintln!("nie: warning: {warning}");
    }
    let preferred = args.port.unwrap_or_else(|| workspace.settings().port);
    let server = match start(
        workspace,
        ServerOptions {
            preferred_port: preferred,
            ollama: None,
        },
    )
    .await
    {
        Ok(server) => server,
        Err(error) => {
            eprintln!("nie: cannot listen on port {preferred} or the ports after it: {error}");
            return ExitCode::FAILURE;
        }
    };
    let url = server.url();
    if server.port() != preferred {
        eprintln!("nie: port {preferred} is in use; using {} instead", server.port());
    }
    println!("NIE is running at {url}");
    println!("Press Ctrl+C to stop.");
    if args.open_browser && !open_browser(&url) {
        println!("(Could not open a browser by itself; open the address above.)");
    }
    let _ = tokio::signal::ctrl_c().await;
    println!("Stopping.");
    server.shutdown().await;
    ExitCode::SUCCESS
}
