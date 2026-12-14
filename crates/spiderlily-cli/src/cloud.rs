//! Cloud commands for a hosted `spiderlily-server`: login, deploy, stats.
//!
//! Credentials live in `~/.config/spiderlily/config.json` (mode `0600`).

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CloudConfig {
    url: String,
    key: String,
}

fn config_path() -> Result<PathBuf, String> {
    #[cfg(windows)]
    let base = std::env::var("APPDATA").map_err(|_| "cannot locate %APPDATA%".to_string())?;
    #[cfg(not(windows))]
    let base = std::env::var("HOME").map_err(|_| "cannot locate $HOME".to_string())?;
    #[cfg(windows)]
    let dir = PathBuf::from(base).join("spiderlily");
    #[cfg(not(windows))]
    let dir = PathBuf::from(base).join(".config").join("spiderlily");
    Ok(dir.join("config.json"))
}

fn load_config() -> Result<CloudConfig, String> {
    let path = config_path()?;
    let text = std::fs::read_to_string(&path)
        .map_err(|_| format!("not logged in (no {}). Run `lily login --url <url> --key <key>` first.", path.display()))?;
    serde_json::from_str(&text).map_err(|e| format!("cannot parse {}: {e}", path.display()))
}

fn save_config(cfg: &CloudConfig) -> Result<PathBuf, String> {
    let path = config_path()?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
    }
    let text = serde_json::to_string_pretty(cfg).map_err(|e| format!("cannot serialize config: {e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&path)
            .and_then(|mut f| {
                use std::io::Write;
                f.write_all(text.as_bytes())
            })
            .map_err(|e| format!("cannot write {}: {e}", path.display()))?;
    }
    #[cfg(not(unix))]
    {
        std::fs::write(&path, text).map_err(|e| format!("cannot write {}: {e}", path.display()))?;
    }
    Ok(path)
}

fn client() -> Result<reqwest::blocking::Client, String> {
    reqwest::blocking::Client::builder()
        .build()
        .map_err(|e| format!("cannot build HTTP client: {e}"))
}

fn api_url(base: &str, path: &str) -> String {
    format!("{}{}", base.trim_end_matches('/'), path)
}

/// `lily login --url <https://...> --key <sl_live_...>`
/// Validates the key against `GET /v1/stats`, then saves it (mode 0600).
pub fn login(url: &str, key: &str) -> i32 {
    let probe = match client() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("error: {e}");
            return 1;
        }
    };
    match probe
        .get(api_url(url, "/v1/stats"))
        .bearer_auth(key)
        .send()
    {
        Ok(resp) if resp.status().is_success() => {}
        Ok(resp) => {
            eprintln!("error: login rejected (HTTP {}); check --url/--key", resp.status());
            return 1;
        }
        Err(e) => {
            eprintln!("error: cannot reach {url}: {e}");
            return 1;
        }
    }
    match save_config(&CloudConfig { url: url.to_string(), key: key.to_string() }) {
        Ok(path) => {
            println!("logged in (credentials saved to {})", path.display());
            0
        }
        Err(e) => {
            eprintln!("error: {e}");
            1
        }
    }
}

/// `lily deploy <pack.json>` — validate locally, then `PUT /v1/packs`.
pub fn deploy(pack_path: &str) -> i32 {
    let cfg = match load_config() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("error: {e}");
            return 1;
        }
    };
    let text = match std::fs::read_to_string(pack_path) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("error: cannot read pack {pack_path}: {e}");
            return 1;
        }
    };
    // Validate locally first: never push a pack that fails to compile.
    let local = match spiderlily_core::Engine::from_pack_json(&text) {
        Ok(e) => e,
        Err(e) => {
            eprintln!("error: pack rejected locally, not deploying: {e}");
            return 1;
        }
    };
    let client = match client() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("error: {e}");
            return 1;
        }
    };
    let resp = match client
        .put(api_url(&cfg.url, "/v1/packs"))
        .bearer_auth(&cfg.key)
        .header("Content-Type", "application/json")
        .body(text)
        .send()
    {
        Ok(r) => r,
        Err(e) => {
            eprintln!("error: deploy request failed: {e}");
            return 1;
        }
    };
    if !resp.status().is_success() {
        let status = resp.status();
        let detail = resp.text().unwrap_or_default();
        eprintln!("error: server rejected the pack (HTTP {status}): {detail}");
        return 1;
    }
    #[derive(Deserialize)]
    struct DeployReport {
        rules: usize,
        load_ms: f64,
    }
    match resp.json::<DeployReport>() {
        Ok(report) => {
            println!(
                "deployed {} rule(s) to {} in {:.1} ms (local check: {} rule(s))",
                report.rules,
                cfg.url,
                report.load_ms,
                local.rule_count()
            );
            0
        }
        Err(e) => {
            eprintln!("error: cannot parse deploy response: {e}");
            1
        }
    }
}

/// `lily stats` — `GET /v1/stats` summary.
pub fn stats() -> i32 {
    let cfg = match load_config() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("error: {e}");
            return 1;
        }
    };
    let client = match client() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("error: {e}");
            return 1;
        }
    };
    #[derive(Deserialize)]
    struct Stats {
        tenant_id: String,
        rules: usize,
        hits: u64,
        escalations: u64,
        safety_overrides: u64,
        hit_rate: f64,
    }
    let resp = match client.get(api_url(&cfg.url, "/v1/stats")).bearer_auth(&cfg.key).send() {
        Ok(r) => r,
        Err(e) => {
            eprintln!("error: stats request failed: {e}");
            return 1;
        }
    };
    if !resp.status().is_success() {
        eprintln!("error: server returned HTTP {}", resp.status());
        return 1;
    }
    match resp.json::<Stats>() {
        Ok(s) => {
            println!("tenant:          {}", s.tenant_id);
            println!("rules:           {}", s.rules);
            println!("hits:            {}", s.hits);
            println!("escalations:     {}", s.escalations);
            println!("safety overrides: {}", s.safety_overrides);
            println!("hit rate:        {:.1}%", s.hit_rate * 100.0);
            0
        }
        Err(e) => {
            eprintln!("error: cannot parse stats response: {e}");
            1
        }
    }
}

/// Parse `lily login|deploy|stats ...` subcommands. Returns `None` when the
/// first arg is not a cloud subcommand (caller falls through to flag parsing).
pub fn dispatch(args: &[String]) -> Option<i32> {
    let (cmd, rest) = args.split_first()?;
    match cmd.as_str() {
        "login" => Some(cmd_login(rest)),
        "deploy" => Some(cmd_deploy(rest)),
        "stats" => {
            if !rest.is_empty() {
                eprintln!("error: `lily stats` takes no arguments");
                return Some(2);
            }
            Some(stats())
        }
        _ => None,
    }
}

fn take_value(args: &[String], i: &mut usize, flag: &str) -> Result<String, String> {
    *i += 1;
    args.get(*i).cloned().ok_or_else(|| format!("missing value for {flag}"))
}

fn cmd_login(rest: &[String]) -> i32 {
    let mut url: Option<String> = None;
    let mut key: Option<String> = None;
    let mut i = 0;
    while i < rest.len() {
        match rest[i].as_str() {
            "--url" => match take_value(rest, &mut i, "--url") {
                Ok(v) => url = Some(v),
                Err(e) => {
                    eprintln!("error: {e}");
                    return 2;
                }
            },
            "--key" => match take_value(rest, &mut i, "--key") {
                Ok(v) => key = Some(v),
                Err(e) => {
                    eprintln!("error: {e}");
                    return 2;
                }
            },
            "-h" | "--help" => {
                println!("Usage: lily login --url <https://...> --key <sl_live_...>");
                return 0;
            }
            other => {
                eprintln!("error: unknown argument for login: {other}");
                return 2;
            }
        }
        i += 1;
    }
    match (url, key) {
        (Some(u), Some(k)) => login(&u, &k),
        _ => {
            eprintln!("error: `lily login` requires --url and --key");
            2
        }
    }
}

fn cmd_deploy(rest: &[String]) -> i32 {
    let mut pack: Option<String> = None;
    let mut i = 0;
    while i < rest.len() {
        match rest[i].as_str() {
            "-h" | "--help" => {
                println!("Usage: lily deploy <pack.json>");
                return 0;
            }
            other if other.starts_with('-') => {
                eprintln!("error: unknown argument for deploy: {other}");
                return 2;
            }
            other => {
                if pack.is_some() {
                    eprintln!("error: `lily deploy` takes exactly one pack path");
                    return 2;
                }
                pack = Some(other.to_string());
            }
        }
        i += 1;
    }
    match pack {
        Some(p) => deploy(&p),
        None => {
            eprintln!("error: usage: lily deploy <pack.json>");
            2
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dispatch_ignores_non_cloud_commands() {
        assert_eq!(dispatch(&[]), None);
        assert_eq!(dispatch(&["--rules".to_string()]), None);
        assert_eq!(dispatch(&["-p".to_string(), "hi".to_string()]), None);
        assert!(dispatch(&["stats".to_string(), "extra".to_string()]).is_some());
    }

    #[test]
    fn api_url_joins_without_double_slash() {
        assert_eq!(api_url("https://x.test/", "/v1/stats"), "https://x.test/v1/stats");
        assert_eq!(api_url("https://x.test", "/v1/stats"), "https://x.test/v1/stats");
    }

    #[test]
    fn deploy_rejects_bad_usage() {
        assert_eq!(cmd_deploy(&[]), 2);
        assert_eq!(cmd_deploy(&["a.json".to_string(), "b.json".to_string()]), 2);
        assert_eq!(cmd_deploy(&["--nope".to_string()]), 2);
    }

    #[test]
    fn login_requires_url_and_key() {
        assert_eq!(cmd_login(&[]), 2);
        assert_eq!(cmd_login(&["--url".to_string(), "https://x".to_string()]), 2);
    }
}
