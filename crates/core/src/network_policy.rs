//! Windows distribution network policy. The launcher and the UI read the same startup snapshot.
use std::{net::IpAddr, path::Path, sync::OnceLock};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
/// Network access levels in ascending order.
pub enum Mode {
    /// Local operations only.
    Offline,
    /// Literal addresses in explicitly trusted networks.
    Intranet,
    /// Remote locations chosen by the user.
    Manual,
}
impl Mode {
    fn parse(s: &str) -> Self {
        match s {
            "manual" => Self::Manual,
            "intranet" => Self::Intranet,
            _ => Self::Offline,
        }
    }
}
/// Immutable policy for this launch.
pub struct Policy {
    /// Effective mode after applying the package ceiling.
    pub mode: Mode,
    /// Local integration API.
    pub api: bool,
    /// Shell extension preloading.
    pub warm: bool,
    /// Administrator application integration.
    pub admin: bool,
    /// Display local usage information in the status row.
    pub resources: bool,
    /// Optional native tools, enabled in the installer.
    pub tools: bool,
    /// Enabled native tool keys parsed once from `network.ini`.
    tool_keys: Vec<String>,
    /// Compile-time maximum network mode string for this build.
    compile_max_manual: bool,
    /// SSH panel is both installed and permitted in this session.
    pub remote_panel: bool,
    /// Only record successful address bar launches after explicit opt-in.
    pub command_history: bool,
    mapped: Option<fn(&Path) -> bool>,
    networks: Vec<(IpAddr, u8)>,
    drives: Vec<char>,
}
static POLICY: OnceLock<Policy> = OnceLock::new();
/// Current policy, absent in stock builds.
pub fn active() -> Option<&'static Policy> {
    POLICY.get()
}
/// Whether connections must be limited.
pub fn restricted() -> bool {
    active().is_some_and(|p| p.mode != Mode::Manual)
}
/// Accept only permitted remote destinations.
pub fn host_allowed(host: &str) -> bool {
    let ok = active().is_none_or(|p| p.allows(host));
    if !ok {
        log::warn!("network policy: remote destination blocked");
    }
    ok
}
/// Check a routed file operation before touching the filesystem.
pub fn check(path: &Path) -> std::io::Result<()> {
    if let Some(p) = active()
        && !p.path_allowed(path)
    {
        log::warn!("network policy: remote path blocked");
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            rust_i18n::t!("io.policy_denied").into_owned(),
        ));
    }
    Ok(())
}
/// Read the installation configuration once before starting the UI.
pub fn init(max: &str, mapped: fn(&Path) -> bool) {
    let data = std::env::current_exe()
        .ok()
        .and_then(|exe| std::fs::read_to_string(exe.with_file_name("network.ini")).ok())
        .unwrap_or_default();
    let mut policy = Policy::parse(&data, max, Vec::new());
    policy.mapped = Some(mapped);
    let _ = POLICY.set(policy);
}
impl Policy {
    fn parse(data: &str, max: &str, drives: Vec<char>) -> Self {
        let get = |key: &str| {
            data.lines()
                .filter_map(|s| s.split_once('='))
                .filter(|(k, _)| *k == key)
                .map(|(_, v)| v.trim())
                .try_fold(None, |previous, v| {
                    if previous.is_some() {
                        Err(())
                    } else {
                        Ok(Some(v))
                    }
                })
                .ok()
                .flatten()
                .unwrap_or("")
        };
        let mode = Mode::parse(get("mode")).min(Mode::parse(max));
        let networks = get("trusted")
            .split(',')
            .filter_map(|s| {
                let (addr, bits) = s.trim().split_once('/')?;
                let addr = addr.parse::<IpAddr>().ok()?;
                let bits = bits.parse::<u8>().ok()?;
                (bits > 0 && bits <= if addr.is_ipv4() { 32 } else { 128 }).then_some((addr, bits))
            })
            .collect();
        let tool_keys: Vec<String> = get("tools")
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect();
        Self {
            mode,
            networks,
            drives,
            mapped: None,
            api: get("api") == "1",
            warm: mode == Mode::Manual && get("warm") == "1",
            admin: get("admin") == "1",
            resources: tool_keys.iter().any(|t| t == "resource"),
            tools: !tool_keys.is_empty(),
            remote_panel: mode == Mode::Manual && tool_keys.iter().any(|t| t == "remote"),
            command_history: get("history") == "1" && tool_keys.iter().any(|t| t == "commands"),
            compile_max_manual: Mode::parse(max) == Mode::Manual,
            tool_keys,
        }
    }
    /// Whether optional native tool `key` is permitted under the active policy snapshot.
    pub fn tool_enabled(&self, key: &str, external: bool) -> bool {
        (!external || (self.mode == Mode::Manual && self.compile_max_manual))
            && self.tool_keys.iter().any(|t| t == key)
    }
    fn allows(&self, host: &str) -> bool {
        match self.mode {
            Mode::Manual => true,
            Mode::Offline => false,
            Mode::Intranet => {
                let Ok(ip) = host.parse::<IpAddr>() else {
                    return false;
                };
                let ip = ip.to_canonical();
                if ip.is_unspecified() || ip.is_multicast() {
                    return false;
                }
                self.networks
                    .iter()
                    .any(|&(network, n)| match (ip, network) {
                        (IpAddr::V4(a), IpAddr::V4(b)) => {
                            (u32::from(a) ^ u32::from(b)).leading_zeros() >= u32::from(n)
                        }
                        (IpAddr::V6(a), IpAddr::V6(b)) => {
                            (u128::from(a) ^ u128::from(b)).leading_zeros() >= u32::from(n)
                        }
                        _ => false,
                    })
            }
        }
    }
    fn path_allowed(&self, path: &Path) -> bool {
        if self.mode == Mode::Manual {
            return true;
        }
        if let Some(url) = crate::remote::RemoteUrl::from_path(path) {
            return url.scheme == crate::remote::Scheme::Mtp || self.allows(&url.host);
        }
        match crate::path::network_hint(path) {
            crate::path::NetworkHint::Network => {
                crate::net::server_of(path).is_some_and(|s| self.allows(&s))
            }
            crate::path::NetworkHint::Drive(c) => {
                !self.drives.contains(&c) && !self.mapped.is_some_and(|test| test(path))
            }
            crate::path::NetworkHint::Not => !path
                .to_string_lossy()
                .replace('/', r"\")
                .starts_with(r"\\.\"),
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn distribution_boundaries() {
        let make = |m| {
            Policy::parse(
                "mode=manual\ntrusted=10.0.0.0/8,fd00::/8,100.65.0.0/16,0.0.0.0/0\napi=1\nwarm=1",
                m,
                vec!['Z'],
            )
        };
        let p = make("intranet");
        assert!(!p.tools && !p.command_history);
        assert!(!Policy::parse("history=1\ntools=search", "manual", vec![]).command_history);
        let enabled = Policy::parse("history=1\ntools=search,commands", "manual", vec![]);
        assert!(enabled.tools && enabled.command_history);
        for h in ["10.1.1.1", "fd00::1", "100.65.1.1"] {
            assert!(p.allows(h));
        }
        for h in [
            "11.0.0.1",
            "100.66.0.1",
            "example.org",
            "::ffff:8.8.8.8",
            "10.0.0.1.example.org",
        ] {
            assert!(!p.allows(h));
        }
        assert!(!p.warm && p.api);
        assert!(make("manual").allows("example.org"));
        assert!(!make("offline").allows("10.0.0.1"));
        assert!(!make("invalid").allows("10.0.0.1"));
        assert!(!Policy::parse("", "manual", vec![]).allows("example.org"));
        #[cfg(windows)]
        {
            assert!(!p.path_allowed(Path::new(r"Z:\Docs")));
            assert!(p.path_allowed(Path::new(r"C:\Docs")));
            assert!(p.path_allowed(Path::new(r"\\10.2.3.4\share")));
            assert!(!p.path_allowed(Path::new(r"\\?\UNC\8.8.8.8\share")));
            assert!(!make("offline").path_allowed(Path::new(r"\\10.2.3.4\share")));
        }
    }
}
