use anyhow::{Context, bail};
use clap::{Parser, Subcommand};

use ps_engine::Engine;
use ps_ipc::{Request, Response};

#[derive(Parser)]
#[command(name = "ps", about = "Personal Search CLI", version)]
struct Cli {
    /// Config file path; defaults are used when absent.
    config: Option<String>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Check daemon liveness.
    Ping,
    /// Show daemon status.
    Status,
    /// Ask the daemon to shut down gracefully.
    Stop,
    /// Lexical Top-K search (files + business notes).
    Search {
        query: Vec<String>,
        /// Number of results to fetch.
        #[arg(long, default_value_t = 20)]
        top_k: usize,
    },
    /// Scan a directory tree into the ObjectIndex.
    Index { root: String },
    /// Add a business note (title body…).
    Note {
        title: String,
        #[arg(allow_hyphen_values = true, trailing_var_arg = true)]
        body: Option<String>,
    },
}

fn endpoint_from_cli(config_path: Option<&str>) -> anyhow::Result<String> {
    let path = config_path.map(std::path::PathBuf::from);
    let config = ps_config::Config::load(path.as_deref()).context("load config")?;
    Ok(config.ipc.endpoint_name)
}

fn run(cli: Cli) -> anyhow::Result<String> {
    let endpoint = endpoint_from_cli(cli.config.as_deref())?;
    let mut conn = ps_ipc::Connection::connect(&endpoint)
        .with_context(|| format!("connect to daemon at '{endpoint}'"))?;
    match cli.command {
        Command::Ping => match conn
            .request(Request::Ping {
                client_version: Engine::version().to_owned(),
            })
            .context("ping request")?
        {
            Response::Pong {
                server_version,
                protocol_major,
                protocol_minor,
            } => Ok(format!(
                "pong server={server_version} protocol={protocol_major}.{protocol_minor}"
            )),
            _ => bail!("unexpected response to ping"),
        },
        Command::Status => match conn.request(Request::Status)? {
            Response::Status {
                server_version,
                uptime_ms,
            } => Ok(format!(
                "status server={server_version} uptime_ms={uptime_ms}"
            )),
            _ => bail!("unexpected response to status"),
        },
        Command::Stop => match conn.request(Request::Shutdown)? {
            Response::Bye => Ok("daemon stopping".into()),
            _ => bail!("unexpected response to stop"),
        },
        Command::Search { query, top_k } => {
            let joined = query.join(" ");
            if joined.is_empty() {
                bail!("empty query");
            }
            match conn.request(Request::Search {
                query: joined,
                top_k,
            })? {
                Response::SearchFound { generation, hits } => {
                    let mut out = format!("generation={generation} n={}\n", hits.len());
                    for hit in hits {
                        out.push_str(&format!(
                            "[{}] {:>8.4} {}\n      {}\n",
                            hit.kind,
                            hit.score,
                            hit.name.replace('\n', " "),
                            hit.path.replace('\n', " "),
                        ));
                    }
                    Ok(out)
                }
                Response::Error { message } => bail!("search rejected: {message}"),
                _ => bail!("unexpected response to search"),
            }
        }
        Command::Index { root } => match conn.request(Request::ScanRoot { root: root.clone() })? {
            Response::ScanDone { files, root } => Ok(format!("indexed {files} files under {root}")),
            Response::Error { message } => bail!("scan rejected: {message}"),
            _ => bail!("unexpected response to index"),
        },
        Command::Note { title, body } => {
            match conn.request(Request::PutNote {
                title,
                body: body.unwrap_or_default(),
            })? {
                Response::NoteStored { id } => Ok(format!("note #{id} stored")),
                Response::Error { message } => bail!("note rejected: {message}"),
                _ => bail!("unexpected response to note"),
            }
        }
    }
}

fn main() {
    let cli = Cli::parse();
    match run(cli) {
        Ok(message) => println!("{message}"),
        Err(e) => {
            eprintln!("error: {e:#}");
            std::process::exit(1);
        }
    }
}
