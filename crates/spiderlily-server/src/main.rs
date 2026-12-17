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
  spiderlily-server frontdoor --name <name> [--upstream-url <url>] [--route <domain>=<url> ...] [--default-route <url>] [--pack <pack>] [--bind <addr:port>] [--data-dir <dir>]
  spiderlily-server create-tenant --name <name> [--upstream-url <url>] [--route <domain>=<url> ...] [--default-route <url>] [--data-dir <dir>]
  spiderlily-server serve [--bind <addr:port>] [--data-dir <dir>]

Commands:
  frontdoor       One command: create tenant + deploy pack + serve (the product)
  create-tenant   Mint an `sl_live_...` API key for a tenant (printed once, stored hashed)
  serve           Start the HTTP API (default bind 0.0.0.0:3000, data dir ./data)

Options:
  --data-dir <dir>       Tenant/pack/escalation storage (default: ./data)
  --route <domain>=<url> Per-domain escalation route (repeatable)
  --default-route <url>  Catch-all escalation upstream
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
        Some("frontdoor") => {
            // The one-command product: create tenant -> deploy pack -> serve.
            let mut name: Option<String> = None;
            let mut upstream_url: Option<String> = None;
            let mut routes: std::collections::HashMap<String, String> = std::collections::HashMap::new();
            let mut default_route: Option<String> = None;
            let mut pack_path: Option<PathBuf> = None;
            let mut bind = "0.0.0.0:8080".to_string();
            let mut data_dir = PathBuf::from("./data");
            while let Some(arg) = args.next() {
                match arg.as_str() {
                    "--name" => name = Some(next_value(&mut args, "--name")?),
                    "--upstream-url" => upstream_url = Some(next_value(&mut args, "--upstream-url")?),
                    "--route" => parse_route(&mut routes, next_value(&mut args, "--route")?)?,
                    "--default-route" => {
                        default_route = Some(next_value(&mut args, "--default-route")?)
                    }
                    "--pack" => pack_path = Some(PathBuf::from(next_value(&mut args, "--pack")?)),
                    "--bind" => bind = next_value(&mut args, "--bind")?,
                    "--data-dir" => data_dir = PathBuf::from(next_value(&mut args, "--data-dir")?),
                    "-h" | "--help" => {
                        println!("{USAGE}");
                        return Ok(());
                    }
                    other => return Err(format!("unknown argument: {other}\n\n{USAGE}")),
                }
            }
            let name = name.ok_or_else(|| "--name <name> is required\n\n{USAGE}".to_string())?;
            let rt = tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()
                .map_err(|e| format!("cannot start runtime: {e}"))?;
            rt.block_on(async move {
                // Phase 1: create tenant (+ pack), then drop this state so the
                // serve phase reloads from disk with the real pack compiled in.
                {
                    let state = AppState::load(&data_dir).await?;
                    let (tenant_id, api_key) = state
                        .create_tenant(
                            &name,
                            upstream_url.clone(),
                            routes.clone(),
                            default_route.clone(),
                        )
                        .await?;
                    if let Some(p) = &pack_path {
                        let bytes = std::fs::read(p)
                            .map_err(|e| format!("cannot read pack {}: {e}", p.display()))?;
                        state.persist_pack(&tenant_id, false, &bytes).await?;
                    }
                    println!("SpiderLily Frontdoor is up. Point your app at this URL:");
                    println!("  http://{bind}/v1/chat/completions");
                    println!("(same request/response shape as your current OpenAI-compatible endpoint)");
                    println!();
                    println!("tenant_id: {tenant_id}");
                    println!("api_key:   {api_key}");
                    println!("(store the key now: only its SHA-256 hash is kept)");
                    println!();
                    println!("Hits are answered here, free, in microseconds.");
                    println!("Misses forward to {} and are logged for the learning loop.",
                        upstream_url.as_deref().or(default_route.as_deref())
                            .unwrap_or("(no upstream configured: misses escalate)"));
                    let mut route_rows: Vec<_> = routes.iter().collect();
                    route_rows.sort();
                    for (domain, url) in route_rows {
                        println!("  route {domain} -> {url}");
                    }
                    if let Some(url) = &default_route {
                        println!("  default route -> {url}");
                    }
                    println!();
                    println!("Money view (repeatable share of your misses):");
                    println!("  .venv/bin/python -m spiderlily.report --url http://{bind} --key <api_key> --llm-cost 0.99 --svg decay.svg");
                }
                // Phase 2: serve with the persisted pack loaded.
                let state = AppState::load(&data_dir).await?;
                let app = spiderlily_server::routes::router(state.clone());
                let listener = tokio::net::TcpListener::bind(&bind)
                    .await
                    .map_err(|e| format!("cannot bind {bind}: {e}"))?;
                println!("serving on {bind} ({} tenant(s)) - ctrl-c to stop", state.tenant_count());
                axum::serve(listener, app)
                    .with_graceful_shutdown(async {
                        let _ = tokio::signal::ctrl_c().await;
                    })
                    .await
                    .map_err(|e| format!("server error: {e}"))
            })
        }
        Some("create-tenant") => {
            let mut name: Option<String> = None;
            let mut upstream_url: Option<String> = None;
            let mut routes: std::collections::HashMap<String, String> = std::collections::HashMap::new();
            let mut default_route: Option<String> = None;
            let mut data_dir = PathBuf::from("./data");
            while let Some(arg) = args.next() {
                match arg.as_str() {
                    "--name" => name = Some(next_value(&mut args, "--name")?),
                    "--upstream-url" => upstream_url = Some(next_value(&mut args, "--upstream-url")?),
                    "--route" => parse_route(&mut routes, next_value(&mut args, "--route")?)?,
                    "--default-route" => default_route = Some(next_value(&mut args, "--default-route")?),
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
                let (tenant_id, api_key) = state.create_tenant(&name, upstream_url, routes, default_route).await?;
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

fn parse_route(
    routes: &mut std::collections::HashMap<String, String>,
    spec: String,
) -> Result<(), String> {
    let (domain, url) = spec
        .split_once('=')
        .ok_or_else(|| format!("--route expects <domain>=<url>, got {spec:?}\n\n{USAGE}"))?;
    if domain.trim().is_empty() || url.trim().is_empty() {
        return Err(format!(
            "--route expects <domain>=<url>, got {spec:?}\n\n{USAGE}"
        ));
    }
    routes.insert(domain.trim().to_lowercase(), url.trim().to_string());
    Ok(())
}

fn next_value(args: &mut std::iter::Peekable<std::vec::IntoIter<String>>, flag: &str) -> Result<String, String> {
    args.next().ok_or_else(|| format!("missing value for {flag}"))
}
