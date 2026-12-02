use crate::config::SshTunnelConfig;
use std::io::Read;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use thiserror::Error;

const CREATE_NO_WINDOW: u32 = 0x08000000;

#[derive(Debug, Error)]
pub enum SshTunnelError {
    #[error("SSH host is empty in ssh_tunnel config")]
    EmptyHost,
    #[error("could not find ssh.exe in PATH, Windows OpenSSH, or Git for Windows")]
    SshBinaryNotFound,
    #[error("SSH identity file not found: {0}")]
    IdentityFileNotFound(PathBuf),
}

struct ActiveChild {
    child: Option<Child>,
}

/// Manages a hidden, auto-reconnecting `ssh -D 127.0.0.1:<port> -N` SOCKS5 tunnel process
/// and guarantees clean teardown when disabled or when Reticle exits.
pub struct SshTunnelManager {
    generation: Arc<AtomicU64>,
    active_child: Arc<Mutex<ActiveChild>>,
    active_config: Option<SshTunnelConfig>,
}

impl Default for SshTunnelManager {
    fn default() -> Self {
        Self::new()
    }
}

impl SshTunnelManager {
    pub fn new() -> Self {
        Self {
            generation: Arc::new(AtomicU64::new(0)),
            active_child: Arc::new(Mutex::new(ActiveChild { child: None })),
            active_config: None,
        }
    }

    /// Reconciles the background SSH tunnel with the latest config.
    /// No-ops if the enabled tunnel configuration hasn't changed.
    pub fn sync(&mut self, cfg: Option<&SshTunnelConfig>) -> Result<(), SshTunnelError> {
        let desired = cfg.filter(|c| c.enabled && c.is_configured()).cloned();
        if desired == self.active_config {
            return Ok(());
        }

        self.stop();

        let Some(tunnel_cfg) = desired else {
            return Ok(());
        };

        let ssh_bin = find_ssh_binary().ok_or(SshTunnelError::SshBinaryNotFound)?;
        let args = build_ssh_args(&tunnel_cfg)?;

        let my_gen = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        let gen_ref = Arc::clone(&self.generation);
        let child_slot = Arc::clone(&self.active_child);
        let host_label = tunnel_cfg.host.clone();
        let local_port = tunnel_cfg.local_port;

        log::info!(
            "Starting managed SSH SOCKS5 tunnel: {} -> 127.0.0.1:{} (bin={})",
            host_label,
            local_port,
            ssh_bin.display()
        );

        let _ = thread::Builder::new()
            .name("ssh-tunnel".to_string())
            .spawn(move || {
                let mut backoff = Duration::from_secs(2);
                while gen_ref.load(Ordering::SeqCst) == my_gen {
                    let started = Instant::now();
                    let spawn_res = Command::new(&ssh_bin)
                        .args(&args)
                        .stdin(Stdio::null())
                        .stdout(Stdio::null())
                        .stderr(Stdio::piped())
                        .creation_flags(CREATE_NO_WINDOW)
                        .spawn();

                    match spawn_res {
                        Ok(child) => {
                            let pid = child.id();
                            log::info!(
                                "SSH tunnel spawned (pid={pid}, local=127.0.0.1:{local_port})"
                            );
                            if let Ok(mut guard) = child_slot.lock() {
                                if gen_ref.load(Ordering::SeqCst) != my_gen {
                                    let mut child = child;
                                    let _ = child.kill();
                                    let _ = child.wait();
                                    break;
                                }
                                guard.child = Some(child);
                            }

                            // Poll child exit while respecting instant cancellation on stop/gen bump.
                            loop {
                                if gen_ref.load(Ordering::SeqCst) != my_gen {
                                    kill_active_child(&child_slot);
                                    return;
                                }
                                let exited = if let Ok(mut guard) = child_slot.lock() {
                                    match guard.child.as_mut() {
                                        Some(c) => match c.try_wait() {
                                            Ok(Some(status)) => {
                                                let mut err_text = String::new();
                                                if let Some(mut se) = c.stderr.take() {
                                                    let _ = se.read_to_string(&mut err_text);
                                                }
                                                let err_line = err_text
                                                    .lines()
                                                    .find(|l| !l.trim().is_empty())
                                                    .unwrap_or("")
                                                    .trim();
                                                if err_line.is_empty() {
                                                    log::warn!(
                                                        "SSH tunnel (pid={pid}) exited with {status}"
                                                    );
                                                } else {
                                                    log::warn!(
                                                        "SSH tunnel (pid={pid}) exited with {status}: {err_line}"
                                                    );
                                                }
                                                guard.child = None;
                                                true
                                            }
                                            Ok(None) => false,
                                            Err(err) => {
                                                log::warn!("SSH tunnel wait error: {err}");
                                                guard.child = None;
                                                true
                                            }
                                        },
                                        None => true,
                                    }
                                } else {
                                    true
                                };
                                if exited {
                                    break;
                                }
                                thread::sleep(Duration::from_millis(250));
                            }

                            if started.elapsed() > Duration::from_secs(30) {
                                backoff = Duration::from_secs(2);
                            }
                        }
                        Err(err) => {
                            log::warn!("Failed to spawn ssh tunnel ({}): {err}", ssh_bin.display());
                        }
                    }

                    // Interruptible reconnect backoff
                    let sleep_until = Instant::now() + backoff;
                    while Instant::now() < sleep_until {
                        if gen_ref.load(Ordering::SeqCst) != my_gen {
                            return;
                        }
                        thread::sleep(Duration::from_millis(200));
                    }
                    backoff = (backoff * 2).min(Duration::from_secs(15));
                }
            });

        self.active_config = Some(tunnel_cfg);
        Ok(())
    }

    pub fn stop(&mut self) {
        self.generation.fetch_add(1, Ordering::SeqCst);
        kill_active_child(&self.active_child);
        if self.active_config.take().is_some() {
            log::info!("Stopped managed SSH SOCKS5 tunnel");
        }
    }
}

impl Drop for SshTunnelManager {
    fn drop(&mut self) {
        self.stop();
    }
}

fn kill_active_child(slot: &Mutex<ActiveChild>) {
    if let Ok(mut guard) = slot.lock()
        && let Some(mut child) = guard.child.take()
    {
        let _ = child.kill();
        let _ = child.wait();
    }
}

pub fn expand_tilde(path: &str) -> PathBuf {
    let trimmed = path.trim();
    if let Some(rest) = trimmed
        .strip_prefix("~/")
        .or_else(|| trimmed.strip_prefix("~\\"))
        && let Some(home) = std::env::var_os("USERPROFILE")
    {
        return PathBuf::from(home).join(rest);
    }
    PathBuf::from(trimmed)
}

pub fn build_ssh_args(cfg: &SshTunnelConfig) -> Result<Vec<String>, SshTunnelError> {
    let host = cfg.host.trim();
    if host.is_empty() {
        return Err(SshTunnelError::EmptyHost);
    }

    let mut args = Vec::with_capacity(14);
    if let Some(ref raw_id) = cfg.identity_file {
        let trimmed = raw_id.trim();
        if !trimmed.is_empty() {
            let expanded = expand_tilde(trimmed);
            if !expanded.exists() {
                return Err(SshTunnelError::IdentityFileNotFound(expanded));
            }
            args.push("-i".to_string());
            args.push(expanded.to_string_lossy().into_owned());
        }
    }

    args.extend([
        "-D".to_string(),
        format!("127.0.0.1:{}", cfg.local_port),
        "-N".to_string(),
        "-o".to_string(),
        "BatchMode=yes".to_string(),
        "-o".to_string(),
        "ExitOnForwardFailure=yes".to_string(),
        "-o".to_string(),
        "ServerAliveInterval=30".to_string(),
        "-o".to_string(),
        "ServerAliveCountMax=3".to_string(),
        "-p".to_string(),
        cfg.port.to_string(),
        host.to_string(),
    ]);
    Ok(args)
}

pub fn find_ssh_binary() -> Option<PathBuf> {
    // Prefer Git for Windows OpenSSH when installed so keys with inherited/orphaned Windows ACLs
    // aren't rejected by System32\OpenSSH's strict NTFS SID checks; fall back to PATH / System32.
    for preferred in [
        r"C:\Program Files\Git\usr\bin\ssh.exe",
        r"C:\Program Files (x86)\Git\usr\bin\ssh.exe",
    ] {
        let p = Path::new(preferred);
        if p.is_file() {
            return Some(p.to_path_buf());
        }
    }
    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let candidate = dir.join("ssh.exe");
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    let sys_ssh = Path::new(r"C:\Windows\System32\OpenSSH\ssh.exe");
    if sys_ssh.is_file() {
        return Some(sys_ssh.to_path_buf());
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_non_interactive_socks5_ssh_args() {
        let cfg = SshTunnelConfig {
            enabled: true,
            host: "user@proxy.example.com".to_string(),
            port: 2222,
            identity_file: None,
            local_port: 1080,
        };
        let args = build_ssh_args(&cfg).expect("build args");
        assert!(args.windows(2).any(|w| w == ["-D", "127.0.0.1:1080"]));
        assert!(args.contains(&"-N".to_string()));
        assert!(args.windows(2).any(|w| w == ["-p", "2222"]));
        assert_eq!(args.last().map(String::as_str), Some("user@proxy.example.com"));
    }

    #[test]
    fn rejects_empty_host_and_missing_identity_file() {
        let empty_host = SshTunnelConfig {
            enabled: true,
            host: "   ".to_string(),
            port: 22,
            identity_file: None,
            local_port: 1080,
        };
        assert!(matches!(
            build_ssh_args(&empty_host),
            Err(SshTunnelError::EmptyHost)
        ));

        let bad_key = SshTunnelConfig {
            enabled: true,
            host: "root@example.com".to_string(),
            port: 22,
            identity_file: Some(r"Z:\definitely-nonexistent-reticle-key-file".to_string()),
            local_port: 1080,
        };
        assert!(matches!(
            build_ssh_args(&bad_key),
            Err(SshTunnelError::IdentityFileNotFound(_))
        ));
    }

    #[test]
    fn locates_ssh_binary_on_windows() {
        assert!(
            find_ssh_binary().is_some(),
            "expected OpenSSH or Git ssh.exe to be discoverable on Windows"
        );
    }
}
