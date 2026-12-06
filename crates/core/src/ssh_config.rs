//! OpenSSH client configuration (`~/.ssh/config`): reading the hosts it names, resolving the
//! settings that apply to one of them, and changing a single `Host` block in place.
//!
//! Reading follows OpenSSH: for each option the first value obtained wins, going through the
//! file from the top; a `Host` block applies when one of its patterns matches the alias and none
//! of its negated (`!`) patterns does; `Include` pulls other files in where it stands; `Match`
//! blocks are skipped (their conditions need more than an alias to decide).
//!
//! Writing touches only the lines of the block being changed. Comments, other blocks, `Match`,
//! `Include` and options the app does not know are left as they are. Only blocks of the main file
//! that name exactly one host can be changed; the rest is read-only to the app.

use crate::error::{AppError, Result};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

/// Includes nested deeper than this are ignored (OpenSSH has the same kind of limit).
const MAX_INCLUDE_DEPTH: usize = 16;

/// One line split into its keyword (lowercase) and arguments. Comments and blank lines are None.
fn parse_line(line: &str) -> Option<(String, Vec<String>)> {
    let line = line.trim();
    if line.is_empty() || line.starts_with('#') {
        return None;
    }
    let split = line.find(|c: char| c.is_whitespace() || c == '=').unwrap_or(line.len());
    let keyword = line[..split].to_ascii_lowercase();
    let mut rest = line[split..].trim_start();
    if let Some(after) = rest.strip_prefix('=') {
        rest = after.trim_start();
    }
    Some((keyword, split_args(rest)))
}

/// Arguments separated by whitespace; double quotes group an argument that has spaces.
fn split_args(text: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut current = String::new();
    let mut quoted = false;
    let mut started = false;
    for c in text.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                started = true;
            }
            c if c.is_whitespace() && !quoted => {
                if started {
                    args.push(std::mem::take(&mut current));
                    started = false;
                }
            }
            c => {
                current.push(c);
                started = true;
            }
        }
    }
    if started {
        args.push(current);
    }
    args
}

/// A value as written in the file: quoted when it has spaces.
fn quote(value: &str) -> String {
    if value.chars().any(char::is_whitespace) {
        format!("\"{value}\"")
    } else {
        value.to_string()
    }
}

/// `*` and `?` wildcards, as in `Host` patterns (case-insensitive, like OpenSSH).
fn wildcard_match(pattern: &str, text: &str) -> bool {
    let pattern: Vec<char> = pattern.to_lowercase().chars().collect();
    let text: Vec<char> = text.to_lowercase().chars().collect();
    let (mut p, mut t) = (0, 0);
    let (mut star, mut star_t) = (None, 0);
    while t < text.len() {
        if p < pattern.len() && (pattern[p] == '?' || pattern[p] == text[t]) {
            p += 1;
            t += 1;
        } else if p < pattern.len() && pattern[p] == '*' {
            star = Some(p);
            star_t = t;
            p += 1;
        } else if let Some(s) = star {
            p = s + 1;
            star_t += 1;
            t = star_t;
        } else {
            return false;
        }
    }
    pattern[p..].iter().all(|&c| c == '*')
}

/// Whether a `Host` line's patterns select `alias`.
fn host_matches(patterns: &[String], alias: &str) -> bool {
    let mut positive = false;
    for pattern in patterns {
        if let Some(negated) = pattern.strip_prefix('!') {
            if wildcard_match(negated, alias) {
                return false;
            }
        } else if wildcard_match(pattern, alias) {
            positive = true;
        }
    }
    positive
}

/// A pattern that names one host (no wildcards, not negated).
fn is_concrete(pattern: &str) -> bool {
    !pattern.is_empty() && !pattern.contains(['*', '?', '!'])
}

/// Which hosts the options that follow apply to.
#[derive(Clone)]
enum Scope {
    All,
    Hosts(Vec<String>),
    /// `Match` blocks: skipped.
    Never,
}

struct OptionLine {
    scope: Scope,
    keyword: String,
    args: Vec<String>,
}

/// Where a host is named in the configuration.
#[derive(Debug, Clone, PartialEq)]
pub struct HostSite {
    pub alias: String,
    /// The file and the 0-based line of its `Host` line.
    pub file: PathBuf,
    pub line: usize,
    /// It can be changed: its block is in the main file and names only this host.
    pub editable: bool,
}

/// The settings that apply to a host, as OpenSSH would resolve them (unset ones are None).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Resolved {
    pub host_name: Option<String>,
    pub user: Option<String>,
    pub port: Option<u16>,
    /// Every `IdentityFile` that applies, in order, as written (not expanded).
    pub identity_files: Vec<String>,
}

/// The whole configuration: the main file with its includes followed.
pub struct SshConfig {
    main: PathBuf,
    options: Vec<OptionLine>,
    sites: Vec<HostSite>,
}

/// The home folder.
pub fn home_dir() -> Option<PathBuf> {
    std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(Into::into)
}

/// The user running the app (OpenSSH's default login name).
pub fn local_user() -> String {
    std::env::var(if cfg!(windows) { "USERNAME" } else { "USER" }).unwrap_or_default()
}

/// `~/.ssh/config`.
pub fn default_path() -> Option<PathBuf> {
    home_dir().map(|home| home.join(".ssh").join("config"))
}

/// The files an `Include` argument names: relative paths are under `~/.ssh` (next to the main
/// file); `*` and `?` may be used in the last part of the path.
fn include_targets(argument: &str, ssh_dir: &Path) -> Vec<PathBuf> {
    let expanded = expand_tilde(argument);
    let path = if Path::new(&expanded).is_absolute() { PathBuf::from(expanded) } else { ssh_dir.join(expanded) };
    let name = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
    if !name.contains(['*', '?']) {
        return vec![path];
    }
    let Some(dir) = path.parent() else { return Vec::new() };
    let mut found: Vec<PathBuf> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| wildcard_match(&name, &entry.file_name().to_string_lossy()))
        .map(|entry| entry.path())
        .filter(|path| path.is_file())
        .collect();
    found.sort();
    found
}

/// `~/...` becomes a path under the home folder.
pub fn expand_tilde(path: &str) -> String {
    match (path.strip_prefix("~/").or_else(|| path.strip_prefix("~\\")), home_dir()) {
        (Some(rest), Some(home)) => home.join(rest).to_string_lossy().into_owned(),
        _ if path == "~" => home_dir().map(|home| home.to_string_lossy().into_owned()).unwrap_or_default(),
        _ => path.to_string(),
    }
}

/// A path under the home folder written as `~/...`, which reads the same on any machine.
pub fn contract_tilde(path: &str) -> String {
    if let Some(home) = home_dir() {
        if let Ok(rest) = Path::new(path).strip_prefix(&home) {
            return format!("~/{}", rest.to_string_lossy().replace('\\', "/"));
        }
    }
    path.to_string()
}

/// An `IdentityFile` value made into a path: `~`, and the tokens `%d` (home), `%u` (local
/// user), `%h` (host name), `%r` (remote user), `%p` (port) and `%%`. Relative paths are under
/// `~/.ssh`.
pub fn expand_identity(value: &str, host_name: &str, user: &str, port: u16) -> String {
    let home = home_dir().map(|home| home.to_string_lossy().into_owned()).unwrap_or_default();
    let mut out = String::new();
    let mut chars = expand_tilde(value).chars().collect::<Vec<_>>().into_iter().peekable();
    while let Some(c) = chars.next() {
        if c != '%' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('d') => out += &home,
            Some('u') => out += &local_user(),
            Some('h') => out += host_name,
            Some('r') => out += user,
            Some('p') => out += &port.to_string(),
            Some('%') => out.push('%'),
            Some(other) => {
                out.push('%');
                out.push(other);
            }
            None => out.push('%'),
        }
    }
    if Path::new(&out).is_absolute() {
        out
    } else {
        Path::new(&home).join(".ssh").join(out).to_string_lossy().into_owned()
    }
}

impl SshConfig {
    /// Read the configuration. A missing main file is an empty configuration; unreadable
    /// included files are skipped.
    pub fn load(main: &Path) -> Result<Self> {
        let text = match fs::read_to_string(main) {
            Ok(text) => text,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(err) => return Err(AppError::io("reading ~/.ssh/config", err)),
        };
        let mut config = Self { main: main.to_path_buf(), options: Vec::new(), sites: Vec::new() };
        let ssh_dir = main.parent().map(Path::to_path_buf).unwrap_or_default();
        config.collect(main, &text, Scope::All, &ssh_dir, 0);
        Ok(config)
    }

    fn collect(&mut self, file: &Path, text: &str, mut scope: Scope, ssh_dir: &Path, depth: usize) {
        let main = depth == 0;
        for (index, line) in text.lines().enumerate() {
            let Some((keyword, args)) = parse_line(line) else { continue };
            match keyword.as_str() {
                "host" => {
                    let concrete: Vec<&String> = args.iter().filter(|pattern| is_concrete(pattern)).collect();
                    for alias in &concrete {
                        self.sites.push(HostSite {
                            alias: alias.to_string(),
                            file: file.to_path_buf(),
                            line: index,
                            editable: main && args.len() == 1,
                        });
                    }
                    scope = Scope::Hosts(args);
                }
                "match" => scope = Scope::Never,
                "include" if depth < MAX_INCLUDE_DEPTH => {
                    for argument in &args {
                        for target in include_targets(argument, ssh_dir) {
                            if let Ok(included) = fs::read_to_string(&target) {
                                self.collect(&target, &included, scope.clone(), ssh_dir, depth + 1);
                            }
                        }
                    }
                }
                _ => self.options.push(OptionLine { scope: scope.clone(), keyword, args }),
            }
        }
    }

    pub fn main_path(&self) -> &Path {
        &self.main
    }

    /// The hosts named in the configuration, in file order, each once (the first place wins).
    pub fn hosts(&self) -> Vec<HostSite> {
        let mut seen = std::collections::HashSet::new();
        self.sites.iter().filter(|site| seen.insert(site.alias.clone())).cloned().collect()
    }

    pub fn site(&self, alias: &str) -> Option<HostSite> {
        self.sites.iter().find(|site| site.alias == alias).cloned()
    }

    /// The settings that apply to `alias`.
    pub fn resolve(&self, alias: &str) -> Resolved {
        let mut first: HashMap<&str, &Vec<String>> = HashMap::new();
        let mut resolved = Resolved::default();
        for option in &self.options {
            let applies = match &option.scope {
                Scope::All => true,
                Scope::Hosts(patterns) => host_matches(patterns, alias),
                Scope::Never => false,
            };
            if !applies || option.args.is_empty() {
                continue;
            }
            if option.keyword == "identityfile" {
                resolved.identity_files.push(option.args[0].clone());
            } else {
                first.entry(option.keyword.as_str()).or_insert(&option.args);
            }
        }
        resolved.host_name = first.get("hostname").map(|args| args[0].clone());
        resolved.user = first.get("user").map(|args| args[0].clone());
        resolved.port = first.get("port").and_then(|args| args[0].parse().ok());
        resolved
    }

    /// The lines of a host's block (its `Host` line through the line before the next block),
    /// for exporting it as it is.
    pub fn block_text(&self, site: &HostSite) -> Option<String> {
        let text = fs::read_to_string(&site.file).ok()?;
        let lines: Vec<&str> = text.lines().collect();
        let end = block_end(&lines, site.line);
        Some(lines[site.line..end].join("\n").trim_end().to_string())
    }
}

/// The line after the last one of the block starting at `start`.
fn block_end<S: AsRef<str>>(lines: &[S], start: usize) -> usize {
    (start + 1..lines.len())
        .find(|&index| matches!(parse_line(lines[index].as_ref()), Some((keyword, _)) if keyword == "host" || keyword == "match"))
        .unwrap_or(lines.len())
}

/// The settings the app writes in a host's block. `None` removes the option from the block.
#[derive(Debug, Clone, PartialEq)]
pub struct BlockValues {
    pub host_name: Option<String>,
    pub user: Option<String>,
    pub port: Option<u16>,
    pub identity_file: Option<String>,
}

/// The main file as lines, for changing one block at a time.
pub struct ConfigEditor {
    path: PathBuf,
    lines: Vec<String>,
}

impl ConfigEditor {
    pub fn open(path: &Path) -> Result<Self> {
        let text = match fs::read_to_string(path) {
            Ok(text) => text,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(err) => return Err(AppError::io("reading ~/.ssh/config", err)),
        };
        Ok(Self { path: path.to_path_buf(), lines: text.lines().map(str::to_string).collect() })
    }

    #[cfg(test)]
    fn from_text(text: &str) -> Self {
        Self { path: PathBuf::new(), lines: text.lines().map(str::to_string).collect() }
    }

    pub fn text(&self) -> String {
        let mut text = self.lines.join("\n");
        text.push('\n');
        text
    }

    /// The `Host` line of the block that names only `alias`.
    fn find(&self, alias: &str) -> Option<usize> {
        self.lines.iter().position(|line| {
            matches!(parse_line(line), Some((keyword, args)) if keyword == "host" && args.len() == 1 && args[0] == alias)
        })
    }

    /// Whether any `Host` line names `alias` (alone or with others).
    pub fn names(&self, alias: &str) -> bool {
        self.lines
            .iter()
            .any(|line| matches!(parse_line(line), Some((keyword, args)) if keyword == "host" && args.iter().any(|a| a == alias)))
    }

    fn not_editable(alias: &str) -> AppError {
        AppError::new("host_read_only", format!("{alias} is not a block of its own in ~/.ssh/config"))
    }

    /// Where a new block goes: before the first `Host *`, so that its catch-all values do not
    /// win over the new host's own (the first value obtained wins); otherwise at the end.
    fn insert_point(&self) -> usize {
        self.lines
            .iter()
            .position(|line| matches!(parse_line(line), Some((keyword, args)) if keyword == "host" && args == ["*"]))
            .map(|index| {
                // Keep the comments written right above `Host *` with it.
                let mut start = index;
                while start > 0 && self.lines[start - 1].trim_start().starts_with('#') {
                    start -= 1;
                }
                start
            })
            .unwrap_or(self.lines.len())
    }
}

/// A `Host` block for `alias` with the given settings.
pub fn render_block(alias: &str, values: &BlockValues) -> Vec<String> {
    let mut lines = vec![format!("Host {alias}")];
    if let Some(host_name) = &values.host_name {
        lines.push(format!("    HostName {}", quote(host_name)));
    }
    if let Some(user) = &values.user {
        lines.push(format!("    User {}", quote(user)));
    }
    if let Some(port) = values.port {
        lines.push(format!("    Port {port}"));
    }
    if let Some(identity) = &values.identity_file {
        lines.push(format!("    IdentityFile {}", quote(identity)));
    }
    lines
}

impl ConfigEditor {
    /// Add a block for a new host.
    pub fn add(&mut self, alias: &str, values: &BlockValues) {
        self.insert_block(render_block(alias, values));
    }

    /// Add lines copied from another file (an import) as they are.
    pub fn add_raw(&mut self, block: &str) {
        self.insert_block(block.lines().map(str::to_string).collect());
    }

    fn insert_block(&mut self, mut block: Vec<String>) {
        let at = self.insert_point();
        if at > 0 && !self.lines[at - 1].trim().is_empty() {
            block.insert(0, String::new());
        }
        if at < self.lines.len() {
            block.push(String::new());
        }
        self.lines.splice(at..at, block);
    }

    /// Change a host's block: rename it, and set or remove the options the app knows. Other
    /// lines in the block stay.
    pub fn update(&mut self, alias: &str, new_alias: &str, values: &BlockValues) -> Result<()> {
        let start = self.find(alias).ok_or_else(|| Self::not_editable(alias))?;
        if new_alias != alias {
            let indent: String = self.lines[start].chars().take_while(|c| c.is_whitespace()).collect();
            self.lines[start] = format!("{indent}Host {new_alias}");
        }
        let wanted = [
            ("hostname", "HostName", values.host_name.clone()),
            ("user", "User", values.user.clone()),
            ("port", "Port", values.port.map(|port| port.to_string())),
            ("identityfile", "IdentityFile", values.identity_file.clone()),
        ];
        for (keyword, name, value) in wanted {
            let end = block_end(&self.lines, start);
            let existing: Vec<usize> = (start + 1..end)
                .filter(|&index| matches!(parse_line(&self.lines[index]), Some((k, _)) if k == keyword))
                .collect();
            let indent = (start + 1..end)
                .find_map(|index| parse_line(&self.lines[index]).map(|_| self.lines[index].chars().take_while(|c| c.is_whitespace()).collect::<String>()))
                .unwrap_or_else(|| "    ".to_string());
            match (value, existing.first()) {
                (Some(value), Some(&first)) => {
                    let line_indent: String = self.lines[first].chars().take_while(|c| c.is_whitespace()).collect();
                    self.lines[first] = format!("{line_indent}{name} {}", quote(&value));
                    // Later duplicates would be ignored by ssh anyway, but they confuse readers.
                    for &index in existing[1..].iter().rev() {
                        self.lines.remove(index);
                    }
                }
                (Some(value), None) => {
                    // After the block's last option, before any blank lines or comments that
                    // trail it.
                    let at = (start + 1..end).rev().find(|&index| parse_line(&self.lines[index]).is_some()).map_or(start + 1, |index| index + 1);
                    self.lines.insert(at, format!("{indent}{name} {}", quote(&value)));
                }
                (None, _) => {
                    for &index in existing.iter().rev() {
                        self.lines.remove(index);
                    }
                }
            }
        }
        Ok(())
    }

    /// Remove a host's block, and the blank line that separated it from the one before.
    pub fn remove(&mut self, alias: &str) -> Result<()> {
        let start = self.find(alias).ok_or_else(|| Self::not_editable(alias))?;
        let mut end = block_end(&self.lines, start);
        // Comments and blank lines at the end of the block usually belong to the next block.
        while end > start + 1 && parse_line(&self.lines[end - 1]).is_none() {
            end -= 1;
        }
        self.lines.drain(start..end);
        if start > 0 && start <= self.lines.len() && self.lines[start - 1].trim().is_empty() {
            let next_blank = self.lines.get(start).is_none_or(|line| line.trim().is_empty());
            if next_blank {
                self.lines.remove(start - 1);
            }
        }
        Ok(())
    }

    /// Write the file back: through a temporary file, private to the user (OpenSSH refuses a
    /// config others can write). The first time the app changes the file, the original is kept
    /// next to it as `config.awan-drive.bak`.
    pub fn save(&self) -> Result<()> {
        let dir = self.path.parent().ok_or_else(|| AppError::invalid("~/.ssh/config has no folder"))?;
        if !dir.exists() {
            fs::create_dir_all(dir).map_err(|err| AppError::io("creating ~/.ssh", err))?;
            set_mode(dir, 0o700);
        }
        let backup = dir.join("config.awan-drive.bak");
        if self.path.exists() && !backup.exists() {
            fs::copy(&self.path, &backup).map_err(|err| AppError::io("backing up ~/.ssh/config", err))?;
            set_mode(&backup, 0o600);
        }
        let tmp = dir.join(".config.awan-drive.tmp");
        fs::write(&tmp, self.text()).map_err(|err| AppError::io("writing ~/.ssh/config", err))?;
        set_mode(&tmp, 0o600);
        fs::rename(&tmp, &self.path).map_err(|err| AppError::io("saving ~/.ssh/config", err))
    }
}

#[cfg(unix)]
fn set_mode(path: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    let _ = fs::set_permissions(path, fs::Permissions::from_mode(mode));
}

#[cfg(not(unix))]
fn set_mode(_path: &Path, _mode: u32) {}

/// Every block of a configuration text that names concrete hosts, with those names, for
/// importing it. Blocks of wildcards only (`Host *`) and `Match` blocks are left out.
pub fn host_blocks(text: &str) -> Vec<(Vec<String>, String)> {
    let lines: Vec<&str> = text.lines().collect();
    let mut blocks = Vec::new();
    for (index, line) in lines.iter().enumerate() {
        let Some((keyword, args)) = parse_line(line) else { continue };
        if keyword != "host" {
            continue;
        }
        let aliases: Vec<String> = args.iter().filter(|pattern| is_concrete(pattern)).cloned().collect();
        if aliases.is_empty() {
            continue;
        }
        let mut end = block_end(&lines, index);
        while end > index + 1 && parse_line(lines[end - 1]).is_none() {
            end -= 1;
        }
        blocks.push((aliases, lines[index..end].join("\n")));
    }
    blocks
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "\
# global
ServerAliveInterval 30

Host web
    HostName 203.0.113.10
    User deploy
    # comment inside
    ForwardAgent yes

Host db db-replica
    HostName 10.0.0.2

Host *.internal !secret.internal
    User ops

Match host x
    User nobody

Host *
    User fallback
    IdentityFile ~/.ssh/id_default
";

    fn write_sample(dir: &Path) -> PathBuf {
        fs::create_dir_all(dir).unwrap();
        let path = dir.join("config");
        fs::write(&path, SAMPLE).unwrap();
        path
    }

    fn temp_dir() -> PathBuf {
        std::env::temp_dir().join(format!("awan-sshcfg-{}", crate::random_hex(6)))
    }

    #[test]
    fn lines_and_patterns() {
        assert_eq!(parse_line("  HostName=example.com"), Some(("hostname".into(), vec!["example.com".into()])));
        assert_eq!(parse_line("IdentityFile \"/a b/key\""), Some(("identityfile".into(), vec!["/a b/key".into()])));
        assert_eq!(parse_line("# x"), None);
        assert!(wildcard_match("*.internal", "app.INTERNAL"));
        assert!(wildcard_match("db?", "db1"));
        assert!(!wildcard_match("db?", "db12"));
        assert!(host_matches(&["*.internal".into(), "!secret.internal".into()], "app.internal"));
        assert!(!host_matches(&["*.internal".into(), "!secret.internal".into()], "secret.internal"));
    }

    #[test]
    fn hosts_and_first_value_wins() {
        let dir = temp_dir();
        let config = SshConfig::load(&write_sample(&dir)).unwrap();
        let hosts = config.hosts();
        let names: Vec<&str> = hosts.iter().map(|site| site.alias.as_str()).collect();
        assert_eq!(names, ["web", "db", "db-replica"]);
        assert!(hosts[0].editable);
        assert!(!hosts[1].editable, "a block naming two hosts is read-only");

        let web = config.resolve("web");
        assert_eq!(web.host_name.as_deref(), Some("203.0.113.10"));
        assert_eq!(web.user.as_deref(), Some("deploy"));
        assert_eq!(web.identity_files, ["~/.ssh/id_default"]);
        // Inherited from `Host *`; `Match` is skipped.
        assert_eq!(config.resolve("db").user.as_deref(), Some("fallback"));
        assert_eq!(config.resolve("app.internal").user.as_deref(), Some("ops"));
        assert_eq!(config.resolve("secret.internal").user.as_deref(), Some("fallback"));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn includes_are_followed_and_read_only() {
        let dir = temp_dir();
        fs::create_dir_all(dir.join("config.d")).unwrap();
        fs::write(dir.join("config.d").join("work.conf"), "Host work\n  HostName work.example.com\n  Port 2200\n").unwrap();
        fs::write(dir.join("config"), "Include config.d/*.conf\nHost home\n  HostName 192.168.1.2\n").unwrap();
        let config = SshConfig::load(&dir.join("config")).unwrap();
        let hosts = config.hosts();
        assert_eq!(hosts.len(), 2);
        assert_eq!(hosts[0].alias, "work");
        assert!(!hosts[0].editable);
        assert_eq!(config.resolve("work").port, Some(2200));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_missing_file_is_empty() {
        let config = SshConfig::load(&temp_dir().join("config")).unwrap();
        assert!(config.hosts().is_empty());
    }

    #[test]
    fn adding_goes_before_the_catch_all() {
        let mut editor = ConfigEditor::from_text(SAMPLE);
        editor.add(
            "new",
            &BlockValues { host_name: Some("1.2.3.4".into()), user: Some("me".into()), port: Some(2222), identity_file: None },
        );
        let text = editor.text();
        let new_at = text.find("Host new\n    HostName 1.2.3.4\n    User me\n    Port 2222\n").unwrap();
        assert!(new_at < text.find("Host *\n").unwrap());

        let mut empty = ConfigEditor::from_text("");
        empty.add("a", &BlockValues { host_name: Some("a.example".into()), user: None, port: None, identity_file: None });
        assert_eq!(empty.text(), "Host a\n    HostName a.example\n");
    }

    #[test]
    fn updating_touches_only_the_block() {
        let mut editor = ConfigEditor::from_text(SAMPLE);
        let values = BlockValues {
            host_name: Some("198.51.100.7".into()),
            user: None,
            port: Some(2200),
            identity_file: Some("~/.ssh/my key".into()),
        };
        editor.update("web", "web-prod", &values).unwrap();
        let text = editor.text();
        assert!(text.contains(
            "Host web-prod\n    HostName 198.51.100.7\n    # comment inside\n    ForwardAgent yes\n    Port 2200\n    IdentityFile \"~/.ssh/my key\"\n\nHost db db-replica"
        ), "{text}");
        assert!(text.starts_with("# global\nServerAliveInterval 30\n"));
        assert!(text.contains("Host *\n    User fallback\n"));
        // Blocks that name more than one host are not changed.
        assert_eq!(editor.update("db", "db", &values).unwrap_err().code, "host_read_only");
    }

    #[test]
    fn removing_a_block() {
        let mut editor = ConfigEditor::from_text(SAMPLE);
        editor.remove("web").unwrap();
        let text = editor.text();
        assert!(!text.contains("Host web"));
        assert!(!text.contains("ForwardAgent"));
        assert!(text.contains("ServerAliveInterval 30\n\nHost db db-replica"), "{text}");
        assert_eq!(editor.remove("web").unwrap_err().code, "host_read_only");
    }

    #[test]
    fn saving_keeps_a_backup_and_is_private() {
        let dir = temp_dir();
        let path = write_sample(&dir);
        let mut editor = ConfigEditor::open(&path).unwrap();
        editor.remove("web").unwrap();
        editor.save().unwrap();
        assert_eq!(fs::read_to_string(dir.join("config.awan-drive.bak")).unwrap(), SAMPLE);
        assert!(!fs::read_to_string(&path).unwrap().contains("Host web"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        }
        // The backup is the original, not overwritten by later saves.
        let mut editor = ConfigEditor::open(&path).unwrap();
        editor.remove("db").unwrap_err();
        editor.add("x", &BlockValues { host_name: None, user: None, port: None, identity_file: None });
        editor.save().unwrap();
        assert_eq!(fs::read_to_string(dir.join("config.awan-drive.bak")).unwrap(), SAMPLE);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn blocks_for_import() {
        let blocks = host_blocks(SAMPLE);
        let names: Vec<Vec<String>> = blocks.iter().map(|(names, _)| names.clone()).collect();
        assert_eq!(names, vec![vec!["web".to_string()], vec!["db".into(), "db-replica".into()]]);
        assert!(blocks[0].1.ends_with("ForwardAgent yes"));
    }

    #[test]
    fn identity_tokens() {
        // Compared as paths: on Windows the home folder uses "\" and the rest keeps "/".
        let home_path = home_dir().unwrap();
        let home = home_path.to_string_lossy().into_owned();
        assert_eq!(Path::new(&expand_identity("~/.ssh/id_%h", "web", "root", 22)), home_path.join(".ssh").join("id_web"));
        assert_eq!(
            Path::new(&expand_identity("keys/%r@%h-%p", "web", "root", 2200)),
            home_path.join(".ssh").join("keys").join("root@web-2200")
        );
        assert_eq!(contract_tilde(&format!("{home}/.ssh/id")), "~/.ssh/id");
    }
}
