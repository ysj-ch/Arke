//! Minimal read-only `~/.ssh/config` host parser for terminal quick-open entries.
use std::{
    fs,
    path::{Path, PathBuf},
};

/// A concrete SSH host alias from the user's SSH config (wildcards skipped).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SshHost {
    pub alias: String,
    pub host_name: Option<String>,
    pub user: Option<String>,
    pub port: u16,
    pub identity_file: Option<String>,
}

impl SshHost {
    /// Converts this config entry into an `sftp://` URL string for Arke's remote hub.
    pub fn sftp_url(&self) -> Option<String> {
        let host = self.host_name.as_deref().unwrap_or(&self.alias);
        if host.is_empty()
            || host.chars().any(|c| c.is_whitespace() || c.is_control() || matches!(c, '/' | '@' | '?'))
        {
            return None;
        }
        let user_prefix = self
            .user
            .as_deref()
            .filter(|u| !u.is_empty() && !u.chars().any(|c| c.is_whitespace() || c.is_control() || c == '@'))
            .map(|u| format!("{u}@"))
            .unwrap_or_default();
        let host_fmt = if host.contains(':') && !host.starts_with('[') {
            format!("[{host}]")
        } else {
            host.to_owned()
        };
        if self.port == 22 {
            Some(format!("sftp://{user_prefix}{host_fmt}/"))
        } else {
            Some(format!("sftp://{user_prefix}{host_fmt}:{}/", self.port))
        }
    }
}

/// Returns true when the host is clearly a Git-only SSH endpoint (no SFTP or shell).
pub fn is_git_host(host: &SshHost) -> bool {
    if host.user.as_deref().is_some_and(|u| u.eq_ignore_ascii_case("git")) {
        return true;
    }
    let target = host
        .host_name
        .as_deref()
        .unwrap_or(&host.alias)
        .trim_end_matches('.')
        .to_ascii_lowercase();
    const GIT_HOSTS: [&str; 7] = [
        "github.com",
        "ssh.github.com",
        "gitlab.com",
        "gitee.com",
        "bitbucket.org",
        "codeberg.org",
        "ssh.dev.azure.com",
    ];
    GIT_HOSTS
        .iter()
        .any(|g| target == *g || target.ends_with(&format!(".{g}")))
}

/// Parses concrete `Host` blocks from SSH config text.
pub fn parse(text: &str) -> Vec<SshHost> {
    let mut out = Vec::new();
    let mut current: Vec<SshHost> = Vec::new();
    let flush = |out: &mut Vec<SshHost>, cur: &mut Vec<SshHost>| {
        out.extend(cur.drain(..));
    };
    for raw in text.lines() {
        let line = raw.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let Some((key, val)) = line
            .split_once(|c: char| c.is_whitespace() || c == '=')
            .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().trim_start_matches('=').trim()))
        else {
            continue;
        };
        if val.is_empty() {
            continue;
        }
        match key.as_str() {
            "host" => {
                flush(&mut out, &mut current);
                for token in val.split_whitespace() {
                    if token.contains(['*', '?', '!']) {
                        continue;
                    }
                    current.push(SshHost {
                        alias: token.to_owned(),
                        host_name: None,
                        user: None,
                        port: 22,
                        identity_file: None,
                    });
                }
            }
            "match" => flush(&mut out, &mut current),
            "hostname" => {
                for h in &mut current {
                    h.host_name.get_or_insert_with(|| val.to_owned());
                }
            }
            "user" => {
                for h in &mut current {
                    h.user.get_or_insert_with(|| val.to_owned());
                }
            }
            "port" => {
                if let Ok(port) = val.parse::<u16>()
                    && port > 0
                {
                    for h in &mut current {
                        if h.port == 22 {
                            h.port = port;
                        }
                    }
                }
            }
            "identityfile" => {
                for h in &mut current {
                    h.identity_file.get_or_insert_with(|| val.trim_matches('"').to_owned());
                }
            }
            _ => {}
        }
    }
    flush(&mut out, &mut current);
    out.retain(|h| !is_git_host(h));
    out.truncate(32);
    out
}

/// Reads `~/.ssh/config` (or `%USERPROFILE%\.ssh\config`), returning an empty list if absent.
pub fn hosts() -> Vec<SshHost> {
    let Some(home) = std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
    else {
        return Vec::new();
    };
    hosts_from(&home.join(".ssh").join("config"))
}

pub fn hosts_from(path: &Path) -> Vec<SshHost> {
    let Ok(meta) = fs::metadata(path) else {
        return Vec::new();
    };
    if !meta.is_file() || meta.len() > 256 * 1024 {
        return Vec::new();
    }
    fs::read_to_string(path).map_or_else(|_| Vec::new(), |text| parse(&text))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parses_concrete_hosts_only() {
        let cfg = r"
        # global default
        Host *
            ServerAliveInterval 30
        Host dev-box
            HostName 10.0.0.8
            User alice
            Port 2222
            IdentityFile ~/.ssh/id_ed25519
        Host github-me
            HostName github.com
            User git
        Host staging *.internal
            HostName staging.example.com
            User deploy
        ";
        let list = parse(cfg);
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].alias, "dev-box");
        assert_eq!(list[0].sftp_url().as_deref(), Some("sftp://alice@10.0.0.8:2222/"));
        assert_eq!(list[1].alias, "staging");
        assert_eq!(list[1].sftp_url().as_deref(), Some("sftp://deploy@staging.example.com/"));
    }
}
