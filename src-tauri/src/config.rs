//! Loads and checks `servers.json`.

use std::{
    collections::{BTreeMap, HashSet},
    fs::{self, OpenOptions},
    io::{ErrorKind, Write},
    path::{Path, PathBuf},
};

use serde::{Deserialize, Deserializer};

/// Written on first run. `build.rs` picks `default-servers.json`, or the example without it.
pub const DEFAULT_CONFIG: &str = include_str!(concat!(env!("OUT_DIR"), "/default-servers.json"));

#[derive(Debug, Clone, PartialEq)]
pub struct Server {
    pub id: String,
    pub group: String,
    pub name: String,
    pub port: u16,
    /// What clicking the port opens; `None` for servers without a page, such as a database.
    pub url: Option<String>,
    pub launch: Launch,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Launch {
    Command(CommandLaunch),
    Task {
        task: String,
        log_file: Option<PathBuf>,
    },
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct CommandLaunch {
    pub cwd: PathBuf,
    pub command: String,
    pub stop_command: Option<String>,
    pub env: BTreeMap<String, String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawConfig {
    servers: Vec<RawServer>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RawServer {
    id: String,
    group: String,
    name: String,
    port: u16,
    /// Missing means the default URL, `null` means no URL.
    #[serde(default, deserialize_with = "present")]
    url: Option<Option<String>>,
    cwd: Option<PathBuf>,
    command: Option<String>,
    stop_command: Option<String>,
    #[serde(default)]
    env: BTreeMap<String, String>,
    task: Option<String>,
    log_file: Option<PathBuf>,
}

fn present<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Option<String>>, D::Error> {
    Option::deserialize(d).map(Some)
}

/// Reads the config file, creating it with the default servers if it doesn't exist.
pub fn load(path: &Path) -> Result<Vec<Server>, String> {
    let fail = |e: std::io::Error| format!("{}: {e}", path.display());
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(fail)?;
    }
    // `create_new` never overwrites an existing file.
    match OpenOptions::new().write(true).create_new(true).open(path) {
        Ok(mut file) => file.write_all(DEFAULT_CONFIG.as_bytes()).map_err(fail)?,
        Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
        Err(e) => return Err(fail(e)),
    }
    parse(&fs::read_to_string(path).map_err(fail)?)
}

pub fn parse(text: &str) -> Result<Vec<Server>, String> {
    // Some Windows editors put a byte order mark at the start, which serde_json rejects.
    let raw: RawConfig =
        serde_json::from_str(text.trim_start_matches('\u{feff}')).map_err(|e| e.to_string())?;
    let mut ids = HashSet::new();
    raw.servers
        .into_iter()
        .map(|raw| {
            let id = raw.id.clone();
            if id.trim().is_empty() {
                return Err(format!("\"{}\" needs an id", raw.name));
            }
            if !ids.insert(id.clone()) {
                return Err(format!("two servers have the id \"{id}\""));
            }
            check(raw).map_err(|e| format!("server \"{id}\": {e}"))
        })
        .collect()
}

fn check(raw: RawServer) -> Result<Server, String> {
    if raw.port == 0 {
        return Err("port must be between 1 and 65535".into());
    }
    let launch = match (raw.command, raw.task) {
        (Some(command), None) => {
            if raw.log_file.is_some() {
                return Err("logFile only works with task".into());
            }
            Launch::Command(CommandLaunch {
                cwd: raw.cwd.ok_or("command needs a cwd")?,
                command,
                stop_command: raw.stop_command,
                env: raw.env,
            })
        }
        (None, Some(task)) => {
            if raw.cwd.is_some() || raw.stop_command.is_some() || !raw.env.is_empty() {
                return Err("cwd, stopCommand and env only work with command".into());
            }
            Launch::Task {
                task,
                log_file: raw.log_file,
            }
        }
        _ => return Err("needs either command or task, not both".into()),
    };
    Ok(Server {
        id: raw.id,
        group: raw.group,
        name: raw.name,
        port: raw.port,
        url: raw
            .url
            .unwrap_or_else(|| Some(format!("http://localhost:{}", raw.port))),
        launch,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(fields: &str) -> Result<Vec<Server>, String> {
        parse(&format!(
            r#"{{"servers":[{{"id":"a","group":"g","name":"n","port":80,{fields}}}]}}"#
        ))
    }

    #[test]
    fn default_and_example_configs_are_valid() {
        for text in [DEFAULT_CONFIG, include_str!("default-servers.example.json")] {
            let servers = parse(text).unwrap();
            let ports: HashSet<u16> = servers.iter().map(|s| s.port).collect();
            assert!(!servers.is_empty());
            assert_eq!(ports.len(), servers.len(), "every entry has its own port");
        }
    }

    #[test]
    fn url_defaults_to_the_port_and_null_means_none() {
        let url = |f: &str| one(f).unwrap()[0].url.clone();
        let base = r#""cwd":"C:\\x","command":"c""#;
        assert_eq!(url(base).as_deref(), Some("http://localhost:80"));
        assert_eq!(url(&format!(r#"{base},"url":null"#)), None);
        assert_eq!(
            url(&format!(r#"{base},"url":"http://x""#)).as_deref(),
            Some("http://x")
        );
    }

    #[test]
    fn rejects_bad_entries() {
        for (fields, expected) in [
            (r#""cwd":"x""#, "either command or task"),
            (
                r#""cwd":"x","command":"c","task":"t""#,
                "either command or task",
            ),
            (r#""command":"c""#, "needs a cwd"),
            (r#""task":"t","stopCommand":"s""#, "only work with command"),
            (
                r#""cwd":"x","command":"c","logFile":"l""#,
                "only works with task",
            ),
            (
                r#""cwd":"x","command":"c","stopComand":"typo""#,
                "stopComand",
            ),
        ] {
            let error = one(fields).unwrap_err();
            assert!(error.contains(expected), "{fields} gave: {error}");
        }
    }

    #[test]
    fn rejects_duplicate_ids() {
        let s = r#"{"id":"a","group":"g","name":"n","port":80,"task":"t"}"#;
        let error = parse(&format!(r#"{{"servers":[{s},{s}]}}"#)).unwrap_err();
        assert!(error.contains("two servers"), "{error}");
    }

    #[test]
    fn creates_the_file_once_and_keeps_edits() {
        let dir = std::env::temp_dir().join(format!("server-home-config-{}", std::process::id()));
        let path = dir.join("nested").join("servers.json");
        assert_eq!(load(&path).unwrap(), parse(DEFAULT_CONFIG).unwrap());
        fs::write(&path, "\u{feff}{\"servers\":[]}").unwrap();
        assert_eq!(load(&path).unwrap().len(), 0);
        fs::remove_dir_all(dir).unwrap();
    }
}
