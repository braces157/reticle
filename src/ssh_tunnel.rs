use crate::config::SshTunnelConfig;
use std::io::{self, BufRead, BufReader, Read};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use thiserror::Error;

const CREATE_NO_WINDOW: u32 = 0x08000000;
const MAX_DIAGNOSTIC_LINE_BYTES: usize = 512;

#[derive(Debug, Error)]
pub enum SshTunnelError {
    #[error("SSH host is empty in ssh_tunnel config")]
    EmptyHost,
    #[error("could not find ssh.exe in PATH, Windows OpenSSH, or Git for Windows")]
    SshBinaryNotFound,
    #[error("SSH identity file not found: {0}")]
    IdentityFileNotFound(PathBuf),
    #[error("failed to spawn SSH tunnel supervisor thread: {0}")]
    ThreadSpawnFailed(String),
}

#[derive(Default)]
struct TunnelWorker {
    stopped: AtomicBool,
    child: Mutex<Option<Child>>,
}

#[derive(Default)]
pub struct SshTunnelManager {
    active: Option<(SshTunnelConfig, Arc<TunnelWorker>)>,
}

impl SshTunnelManager {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn sync(&mut self, cfg: Option<&SshTunnelConfig>) -> Result<(), SshTunnelError> {
        let desired = cfg.filter(|c| c.enabled && c.is_configured());
        if desired == self.active.as_ref().map(|(cfg, _)| cfg) {
            return Ok(());
        }
        self.stop();
        let Some(cfg) = desired else {
            return Ok(());
        };

        let ssh_bin = find_ssh_binary().ok_or(SshTunnelError::SshBinaryNotFound)?;
        let args = build_ssh_args(cfg)?;
        let local_port = cfg.local_port;
        log::info!(
            "Starting managed SSH SOCKS5 tunnel: {} -> 127.0.0.1:{} (bin={})",
            cfg.host,
            local_port,
            ssh_bin.display()
        );

        let worker = Arc::new(TunnelWorker::default());
        let bg_worker = Arc::clone(&worker);
        thread::Builder::new()
            .name("ssh-tunnel".to_string())
            .spawn(move || bg_worker.run(&ssh_bin, &args, local_port))
            .map_err(|e| SshTunnelError::ThreadSpawnFailed(e.to_string()))?;
        self.active = Some((cfg.clone(), worker));
        Ok(())
    }

    pub fn stop(&mut self) {
        if let Some((_, worker)) = self.active.take() {
            worker.stopped.store(true, Ordering::Release);
            if let Some(mut child) = worker
                .child
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .take()
            {
                let _ = child.kill();
                let _ = child.wait();
            }
            log::info!("Stopped managed SSH SOCKS5 tunnel");
        }
    }
}

impl Drop for SshTunnelManager {
    fn drop(&mut self) {
        self.stop();
    }
}

impl TunnelWorker {
    fn run(&self, ssh_bin: &Path, args: &[String], local_port: u16) {
        let mut backoff = Duration::from_secs(2);
        while !self.stopped.load(Ordering::Acquire) {
            let started = Instant::now();
            let child = Command::new(ssh_bin)
                .args(args)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .creation_flags(CREATE_NO_WINDOW)
                .spawn();
            match child {
                Ok(child) => {
                    log::info!(
                        "SSH tunnel spawned (pid={}, local=127.0.0.1:{local_port})",
                        child.id()
                    );
                    self.wait_for_child_exit(child);
                    if started.elapsed() > Duration::from_secs(30) {
                        backoff = Duration::from_secs(2);
                    }
                }
                Err(err) => log::warn!("Failed to spawn ssh tunnel ({}): {err}", ssh_bin.display()),
            }
            self.interruptible_sleep(backoff);
            backoff = (backoff * 2).min(Duration::from_secs(15));
        }
    }

    fn wait_for_child_exit(&self, mut child: Child) {
        let stderr_thread = child.stderr.take().and_then(|stderr| {
            thread::Builder::new()
                .name("ssh-stderr".to_string())
                .spawn(move || drain_first_diagnostic_line(stderr))
                .map_err(|err| log::warn!("Failed to spawn ssh-stderr drain thread: {err}"))
                .ok()
        });
        let exited = {
            let mut slot = self.child.lock().unwrap_or_else(|e| e.into_inner());
            if self.stopped.load(Ordering::Acquire) {
                let _ = child.kill();
                let _ = child.wait();
                drop(slot);
                if let Some(handle) = stderr_thread {
                    let _ = handle.join();
                }
                return;
            }
            *slot = Some(child);
            let mut exit_info = None;
            while let Some(child) = slot.as_mut() {
                match child.try_wait() {
                    Ok(None) => {
                        drop(slot);
                        thread::sleep(Duration::from_millis(250));
                        slot = self.child.lock().unwrap_or_else(|e| e.into_inner());
                        continue;
                    }
                    Ok(Some(status)) => exit_info = Some((child.id(), status)),
                    Err(err) => {
                        log::warn!("SSH tunnel wait error: {err}");
                        let _ = child.kill();
                        let _ = child.wait();
                    }
                }
                *slot = None;
            }
            exit_info
        };
        let diag = stderr_thread.and_then(|h| h.join().ok()).flatten();
        if let Some((pid, status)) = exited {
            match diag {
                Some(line) => log::warn!("SSH tunnel (pid={pid}) exited with {status}: {line}"),
                None => log::warn!("SSH tunnel (pid={pid}) exited with {status}"),
            }
        }
    }

    fn interruptible_sleep(&self, duration: Duration) {
        let until = Instant::now() + duration;
        while Instant::now() < until && !self.stopped.load(Ordering::Acquire) {
            thread::sleep(Duration::from_millis(200));
        }
    }
}

fn drain_first_diagnostic_line(reader: impl Read) -> Option<String> {
    let mut buffered = BufReader::new(reader);
    let mut line = Vec::new();
    let mut first = None;
    while first.is_none() {
        line.clear();
        let mut limited = (&mut buffered).take(MAX_DIAGNOSTIC_LINE_BYTES as u64);
        match limited.read_until(b'\n', &mut line) {
            Ok(0) | Err(_) => break,
            Ok(_) => {
                let text = String::from_utf8_lossy(&line);
                let trimmed = text.trim();
                if !trimmed.is_empty() {
                    first = Some(trimmed.to_string());
                }
            }
        }
    }
    // Keep draining until EOF so a chatty ssh.exe never blocks on a full OS stderr pipe.
    let _ = io::copy(&mut buffered, &mut io::sink());
    first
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
        assert_eq!(
            args.last().map(String::as_str),
            Some("user@proxy.example.com")
        );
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

    #[test]
    fn drain_first_diagnostic_line_reads_first_non_empty_and_drains_large_stream() {
        let mut payload = b"\n   \r\nPermission denied (publickey).\n".to_vec();
        payload.extend(std::iter::repeat_n(b'x', 64 * 1024));
        let mut cursor = io::Cursor::new(payload);
        let diag = drain_first_diagnostic_line(&mut cursor);
        assert_eq!(diag.as_deref(), Some("Permission denied (publickey)."));
        assert_eq!(cursor.position() as usize, cursor.get_ref().len());
    }
}
