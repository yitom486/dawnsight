//! Built-in and custom ACP runtime catalog powered by `turnforge::runtime`.
//!
//! Discovery is strictly read-only and never launches an agent binary or
//! triggers interactive login.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::{json, Value};
use turnforge::runtime::{find_program, lookup, Runtime, BUILTINS, LEGACY_ACP};

/// Resolved launch target for `client/connect`.
pub(super) enum ResolvedRuntime {
    /// Built-in runtime managed by `turnforge::runtime::SessionGroup`.
    Builtin {
        recipe: &'static Runtime,
        program: PathBuf,
        env: BTreeMap<String, String>,
    },
    /// Custom or ACP-with-custom-env process managed by `turnforge::native::stdio`.
    CustomAcp {
        program: PathBuf,
        args: Vec<String>,
        env: BTreeMap<String, String>,
        dialect: turnforge::runtime::Dialect,
    },
}

/// Build the `runtimes/list` payload without spawning any child processes.
pub(super) fn list_runtimes() -> Value {
    let mut entries = Vec::new();
    for recipe in BUILTINS.iter().chain(LEGACY_ACP.iter()) {
        // Skip legacy `claude-acp` from the visible lineup when `claude-native` is already listed
        // unless `claude-agent-acp` is actually installed (same deduplication as before).
        let found_path = recipe.discover();
        if recipe.id == "claude-acp" && found_path.is_none() {
            continue;
        }
        let found = found_path.is_some();
        let looks_logged_in = found && looks_logged_in(recipe.id);
        entries.push(json!({
            "id": recipe.id,
            "name": display_name(recipe.id),
            // Built-in runtimes return empty command/args so `AcpService::runtime_for`
            // routes them through `EngineRuntime::Builtin` (preserving provider
            // dialects such as `Dialect::Antigravity` and native protocols like Pi).
            "command": "",
            "args": [],
            "found": found,
            "looksLoggedIn": looks_logged_in,
            "authHint": auth_hint(recipe.id),
        }));
    }
    json!({ "runtimes": entries })
}

/// Resolve `client/connect` parameters into a concrete launch specification.
pub(super) fn resolve_runtime(params: &Value) -> Result<ResolvedRuntime, String> {
    let runtime_id = params
        .get("runtime")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "client/connect requires runtime".to_string())?;

    let env = parse_env_map(params.get("env"))?;

    if runtime_id == "custom" {
        let raw_command = params
            .get("customCommand")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "custom runtime requires customCommand".to_string())?;
        let program = resolve_program_path(raw_command)?;
        let args = params
            .get("customArgs")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        return Ok(ResolvedRuntime::CustomAcp {
            program,
            args,
            env,
            dialect: turnforge::runtime::Dialect::Standard,
        });
    }

    // Legacy ACP bridge fallback IDs (`codex-acp` -> local `codex-acp` binary if installed).
    if runtime_id == "codex-acp" {
        let program = find_program("codex-acp")
            .ok_or_else(|| "codex-acp executable not found on PATH".to_string())?;
        return Ok(ResolvedRuntime::CustomAcp {
            program,
            args: Vec::new(),
            env,
            dialect: turnforge::runtime::Dialect::Standard,
        });
    }

    let recipe = lookup(runtime_id)
        .or_else(|| LEGACY_ACP.iter().find(|r| r.id == runtime_id))
        .ok_or_else(|| format!("unknown runtime: {runtime_id}"))?;

    let program = recipe
        .discover()
        .ok_or_else(|| format!("runtime {} executable not found on PATH", recipe.id))?;

    // Standard ACP runtimes with explicit per-profile env overrides go through
    // `stdio` directly so `AcpAgentConfig::envs` propagates those variables.
    if recipe.protocol == turnforge::runtime::Protocol::Acp && !env.is_empty() {
        return Ok(ResolvedRuntime::CustomAcp {
            program,
            args: recipe.acp_args.iter().map(|s| (*s).to_string()).collect(),
            env,
            dialect: recipe.dialect.unwrap_or_default(),
        });
    }

    Ok(ResolvedRuntime::Builtin {
        recipe,
        program,
        env,
    })
}

fn resolve_program_path(raw: &str) -> Result<PathBuf, String> {
    let candidate = Path::new(raw);
    if candidate.is_absolute() {
        if candidate.is_file() {
            return Ok(candidate.to_path_buf());
        }
        return Err(format!("agent executable not found: {raw}"));
    }
    if raw.contains(['/', '\\']) {
        let canonical = std::fs::canonicalize(candidate)
            .map_err(|_| format!("agent executable not found: {raw}"))?;
        if canonical.is_file() {
            return Ok(canonical);
        }
        return Err(format!("agent executable not found: {raw}"));
    }
    find_program(raw).ok_or_else(|| format!("agent executable not found on PATH: {raw}"))
}

fn parse_env_map(value: Option<&Value>) -> Result<BTreeMap<String, String>, String> {
    let mut map = BTreeMap::new();
    let Some(obj) = value.and_then(Value::as_object) else {
        return Ok(map);
    };
    for (key, val) in obj {
        if key.is_empty() || key.contains(['=', '\0']) {
            return Err(format!("invalid env variable name: {key}"));
        }
        if let Some(s) = val.as_str() {
            if s.contains('\0') {
                return Err(format!("invalid env variable value for {key}"));
            }
            map.insert(key.clone(), s.to_string());
        }
    }
    Ok(map)
}

fn display_name(id: &str) -> &'static str {
    match id {
        "codex-native" => "ChatGPT",
        "claude-native" | "claude-acp" => "Claude",
        "pi-native" => "Pi",
        "antigravity-cli" => "Antigravity",
        "copilot" => "GitHub Copilot",
        "opencode" => "OpenCode",
        "cursor-cli" => "Cursor",
        "deepseek" => "DeepSeek",
        "gemini" => "Gemini",
        _ => "Agent",
    }
}

fn auth_hint(id: &str) -> &'static str {
    match id {
        "codex-native" => "请运行 `codex login` 或配置 OPENAI_API_KEY / ~/.codex/config.toml",
        "claude-native" | "claude-acp" => "请运行 `claude login` 或配置 ANTHROPIC_API_KEY",
        "gemini" => "请运行 `gemini` 完成 Google 登录或配置 GEMINI_API_KEY",
        "opencode" => "请运行 `opencode` 完成模型供应商配置",
        "cursor-cli" => "请运行 `agent login` 完成 Cursor 登录",
        "copilot" => "请运行 `copilot` 完成 GitHub 登录",
        "antigravity-cli" => "请运行 `agy` 完成账号登录",
        "deepseek" => "请运行 `dsh` 完成 DeepSeek 登录",
        "pi-native" => "请先配置 Pi CLI 的模型凭据",
        _ => "请先完成对应 CLI 的登录配置",
    }
}

fn env_non_empty(name: &str) -> bool {
    std::env::var(name)
        .ok()
        .is_some_and(|val| !val.trim().is_empty())
}

fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
}

fn looks_logged_in(id: &str) -> bool {
    match id {
        "codex-native" => {
            if env_non_empty("CODEX_API_KEY") || env_non_empty("OPENAI_API_KEY") {
                return true;
            }
            let codex_home = std::env::var_os("CODEX_HOME")
                .map(PathBuf::from)
                .or_else(|| home_dir().map(|h| h.join(".codex")));
            codex_home.is_some_and(|dir| {
                dir.join("auth.json").is_file() || dir.join("config.toml").is_file()
            })
        }
        "claude-native" | "claude-acp" => {
            if env_non_empty("ANTHROPIC_API_KEY") {
                return true;
            }
            let claude_dir = std::env::var_os("CLAUDE_CONFIG_DIR")
                .map(PathBuf::from)
                .or_else(|| home_dir().map(|h| h.join(".claude")));
            claude_dir.is_some_and(|dir| dir.join(".credentials.json").is_file())
                || home_dir().is_some_and(|h| h.join(".claude.json").is_file())
        }
        "gemini" => {
            if env_non_empty("GEMINI_API_KEY") || env_non_empty("GOOGLE_API_KEY") {
                return true;
            }
            home_dir().is_some_and(|h| {
                let g = h.join(".gemini");
                g.join("oauth_creds.json").is_file() || g.join("settings.json").is_file()
            })
        }
        "opencode" => {
            let xdg_data = std::env::var_os("XDG_DATA_HOME")
                .map(PathBuf::from)
                .or_else(|| home_dir().map(|h| h.join(".local").join("share")));
            let xdg_config = std::env::var_os("XDG_CONFIG_HOME")
                .map(PathBuf::from)
                .or_else(|| home_dir().map(|h| h.join(".config")));
            xdg_data.is_some_and(|d| d.join("opencode").join("auth.json").is_file())
                || xdg_config.is_some_and(|c| {
                    let o = c.join("opencode");
                    o.join("opencode.json").is_file() || o.join("config.json").is_file()
                })
        }
        _ => true,
    }
}
