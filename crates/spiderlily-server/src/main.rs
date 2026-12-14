//! `spiderlily-server`: multi-tenant rule-engine server.
//!
//! ```text
//! spiderlily-server create-tenant --name acme [--upstream-url URL] [--data-dir ./data]
//! spiderlily-server serve [--bind 0.0.0.0:3000] [--data-dir ./data]
//! ```

use std::path::PathBuf;
use std::process::ExitCode;

use spiderlily_server::AppState;

const USAGE: &str = "\
Usage:
  spiderlily-server create-tenant --name <name> [--upstream-url <url>] [--data-dir <dir>]
  spiderlily-server serve [--bind <addr:port>] [--data-dir <dir>]

Commands:
  create-tenant   Mint an `sl_live_...` API key for a tenant (printed once, stored hashed)
  serve           Start the HTTP API (default bind 0.0.0.0:3000, data dir ./data)

Options:
  --data-dir <dir>       Tenant/pack/escalation storage (default: ./data)
  -h, --help             Show this help";

fn main() -> ExitCode {
    match run(std::env::args().skip(1).collect()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(msg) => {
            eprintln!("error: {msg}");
            ExitCode::FAILURE
        }
    }
}

fn run(args: Vec<String>) -> Result<(), String> {
    let mut args = args.into_iter().peekable();
    match args.next().as_deref() {
        Some("create-tenant") => {
            let mut name: Option<String> = None;
            let mut upstream_url: Option<String> = None;
            let mut data_dir = PathBuf::from("./data");
            while let Some(arg) = args.next() {
                match arg.as_str() {
                    "--name" => name = Some(next_value(&mut args, "--name")?),
                    "--upstream-url" => upstream_url = Some(next_value(&mut args, "--upstream-url")?),
                    "--data-dir" => data_dir = PathBuf::from(next_value(&mut args, "--data-dir")?),
                    "-h" | "--help" => {
                        println!("{USAGE}");
                        return Ok(());
                    }
                    other => return Err(format!("unknown argument: {other}\n\n{USAGE}")),
                }
            }
            let name = name.ok_or_else(|| "--name <name> is required\n\n{USAGE}".to_string())?;
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|e| format!("cannot start runtime: {e}"))?;
            rt.block_on(async move {
                let state = AppState::load(&data_dir).await?;
                let (tenant_id, api_key) = state.create_tenant(&name, upstream_url).await?;
                println!("tenant_id: {tenant_id}");
                println!("api_key:   {api_key}");
                println!("(store the key now: only its SHA-256 hash is kept in tenants.json)");
                Ok::<(), String>(())
            })
        }
        Some("serve") => {
            let mut bind = "0.0.0.0:3000".to_string();
            let mut data_dir = PathBuf::from("./data");
            while let Some(arg) = args.next() {
                match arg.as_str() {
                    "--bind" => bind = next_value(&mut args, "--bind")?,
                    "--data-dir" => data_dir = PathBuf::from(next_value(&mut args, "--data-dir")?),
                    "-h" | "--help" => {
                        println!("{USAGE}");
                        return Ok(());
                    }
                    other => return Err(format!("unknown argument: {other}\n\n{USAGE}")),
                }
            }
            let rt = tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()
                .map_err(|e| format!("cannot start runtime: {e}"))?;
            rt.block_on(async move {
                let state = AppState::load(&data_dir).await?;
                let app = spiderlily_server::routes::router(state.clone());
                let listener = tokio::net::TcpListener::bind(&bind)
                    .await
                    .map_err(|e| format!("cannot bind {bind}: {e}"))?;
                println!("spiderlily-server on {bind} ({} tenant(s))", state.tenant_count());
                axum::serve(listener, app)
                    .with_graceful_shutdown(async {
                        let _ = tokio::signal::ctrl_c().await;
                    })
                    .await
                    .map_err(|e| format!("server error: {e}"))
            })
        }
        Some("-h") | Some("--help") | None => {
            println!("{USAGE}");
            Ok(())
        }
        Some(other) => Err(format!("unknown command: {other}\n\n{USAGE}")),
    }
}

fn next_value(args: &mut std::iter::Peekable<std::vec::IntoIter<String>>, flag: &str) -> Result<String, String> {
    args.next().ok_or_else(|| format!("missing value for {flag}"))
}
