//! A fresh executable so that the process-wide policy cannot affect other tests.
#![cfg(windows)]
use arke_core::{
    fs::{Fs, RealFs},
    network_policy,
    remote::RemoteUrl,
};
use arke_remote::{RemoteError, Remotes, RemotesConfig, RoutingFs};
use std::path::Path;
use std::sync::Arc;

#[test]
fn offline_stops_both_transports_and_the_filesystem_router()
-> Result<(), Box<dyn std::error::Error>> {
    network_policy::init("offline", |p| p.starts_with(r"Z:\"));
    let dir = tempfile::tempdir()?;
    let remotes = Remotes::new(RemotesConfig {
        known_hosts: None,
        cache_dir: dir.path().to_path_buf(),
        secrets: Arc::new(arke_remote::creds::NoSecrets),
        transport: Arc::new(arke_remote::http::WinHttp::new()?),
        portable: Arc::new(arke_remote::mtp::NoDevices),
    });
    let router = RoutingFs::new(Arc::new(RealFs), Arc::clone(&remotes));
    let local = dir.path().join("sample.txt");
    std::fs::write(&local, b"local")?;
    assert_eq!(router.read(&local, 100)?, b"local");
    for path in [
        r"\\127.0.0.1\share",
        r"\\?\UNC\127.0.0.1\share",
        r"Z:\share",
    ] {
        assert!(
            matches!(router.read_dir(Path::new(path)),Err(e) if e.kind()==std::io::ErrorKind::PermissionDenied),
            "{path}"
        );
    }
    for address in ["sftp://demo@127.0.0.1:1/", "davs://127.0.0.1:1/"] {
        let url = RemoteUrl::parse_input(address).ok_or("invalid test URL")?;
        let listed = remotes.list(&url);
        assert!(
            matches!(listed, Err(RemoteError::Denied)),
            "{address}: {:?}",
            listed.err()
        );
        assert!(
            matches!(router.stat(&url.to_path()),Err(e) if e.kind()==std::io::ErrorKind::PermissionDenied)
        );
    }
    Ok(())
}
