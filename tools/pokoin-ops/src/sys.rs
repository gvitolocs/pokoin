use anyhow::{anyhow, bail, Context, Result};
use std::ffi::CString;
use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const MAX_OUTPUT_BYTES: u64 = 4 * 1024 * 1024;

/// Runs a command to completion; stdout on success, stderr in the error otherwise.
pub fn output(program: &str, args: &[&str]) -> Result<String> {
    let out = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .with_context(|| format!("spawn {program}"))?;
    if !out.status.success() {
        bail!(
            "{program} {} exited {}: {}",
            args.join(" "),
            out.status,
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Runs a command with a wall-clock timeout and bounded pipe reads, killing the child's entire
/// process group and reaping the child if it exceeds `timeout`. Prevents hung `journalctl` /
/// `docker exec` calls (and any grandchildren inheriting their pipes) from blocking alert mail.
pub fn output_timeout(program: &str, args: &[&str], timeout: Duration) -> Result<String> {
    let mut cmd = Command::new(program);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // Own process group so timeout kill terminates grandchildren holding stdout/stderr open.
        unsafe {
            cmd.pre_exec(|| {
                libc::setpgid(0, 0);
                Ok(())
            });
        }
    }
    let mut child = cmd.spawn().with_context(|| format!("spawn {program}"))?;

    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();
    let out_handle = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(p) = stdout_pipe {
            let _ = p.take(MAX_OUTPUT_BYTES).read_to_end(&mut buf);
        }
        buf
    });
    let err_handle = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(p) = stderr_pipe {
            let _ = p.take(MAX_OUTPUT_BYTES).read_to_end(&mut buf);
        }
        buf
    });

    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait().with_context(|| format!("wait {program}"))? {
            Some(status) => break status,
            None => {
                if Instant::now() >= deadline {
                    #[cfg(unix)]
                    if let Ok(pgid) = i32::try_from(child.id()) {
                        unsafe {
                            libc::kill(-pgid, libc::SIGKILL);
                        }
                    }
                    let _ = child.kill();
                    let _ = child.wait();
                    bail!(
                        "{program} {} timed out after {}s",
                        args.join(" "),
                        timeout.as_secs()
                    );
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        }
    };

    let stdout = out_handle.join().unwrap_or_default();
    let stderr = err_handle.join().unwrap_or_default();
    if !status.success() {
        bail!(
            "{program} {} exited {}: {}",
            args.join(" "),
            status,
            String::from_utf8_lossy(&stderr).trim()
        );
    }
    Ok(String::from_utf8_lossy(&stdout).into_owned())
}

/// `docker exec <container> psql` over the container's local socket (trust auth).
pub fn psql(container: &str, user: &str, db: &str, sql: &str) -> Result<String> {
    output("docker", &["exec", container, "psql", "-X", "-q", "-A", "-t", "-F", "\t", "-U", user, "-d", db, "-c", sql])
}

pub fn rows(text: &str) -> Vec<Vec<String>> {
    text.lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| l.split('\t').map(|c| c.trim().to_string()).collect())
        .collect()
}

pub fn free_bytes(path: &Path) -> Result<u64> {
    Ok(fs_stats(path)?.2)
}

/// (total, free incl. root-reserved, available to users) in bytes, as df computes them.
pub fn fs_stats(path: &Path) -> Result<(u64, u64, u64)> {
    let c = CString::new(path.as_os_str().as_encoded_bytes()).map_err(|_| anyhow!("bad path"))?;
    let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(c.as_ptr(), &mut st) } != 0 {
        bail!("statvfs {}: {}", path.display(), std::io::Error::last_os_error());
    }
    let f = st.f_frsize as u64;
    Ok((st.f_blocks as u64 * f, st.f_bfree as u64 * f, st.f_bavail as u64 * f))
}

/// True when `path` is the root of a mounted filesystem (its device differs from its parent's).
pub fn is_mountpoint(path: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    let (Ok(me), Some(parent)) = (std::fs::metadata(path), path.parent()) else { return false };
    std::fs::metadata(parent).map(|p| p.dev() != me.dev()).unwrap_or(false)
}

/// First column of `systemctl --failed --plain --no-legend`.
pub fn parse_failed_units(text: &str) -> Vec<String> {
    text.lines()
        .filter_map(|l| l.trim_start().trim_start_matches('●').split_whitespace().next())
        .filter(|u| u.contains('.'))
        .map(str::to_string)
        .collect()
}

pub fn failed_units(user: bool) -> Result<Vec<String>> {
    let mut args = vec!["--failed", "--plain", "--no-legend", "--no-pager"];
    if user {
        args.insert(0, "--user");
    }
    Ok(parse_failed_units(&output("systemctl", &args)?))
}

/// Units made by `systemd-run` (Transient=yes), from `systemctl show -p Id -p Transient`.
pub fn parse_transient(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for block in text.split("\n\n") {
        let id = block.lines().find_map(|l| l.strip_prefix("Id="));
        let transient = block.lines().any(|l| l == "Transient=yes");
        if let (Some(id), true) = (id, transient) {
            out.push(id.to_string());
        }
    }
    out
}

pub fn transient_units(user: bool, units: &[String]) -> Result<Vec<String>> {
    if units.is_empty() {
        return Ok(vec![]);
    }
    let mut args: Vec<&str> = if user { vec!["--user"] } else { vec![] };
    args.extend(["show", "-p", "Id", "-p", "Transient"]);
    args.extend(units.iter().map(String::as_str));
    Ok(parse_transient(&output("systemctl", &args)?))
}

pub fn is_root() -> bool {
    unsafe { libc::geteuid() == 0 }
}

pub const GB: u64 = 1_000_000_000;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_units_plain_and_bulleted() {
        let text = "pokoin-all-cardtrader-daily.service loaded failed failed Pokoin all-game\n\
                    ● run-p1160974-i1160975.service loaded failed failed [systemd-run] x\n\n";
        assert_eq!(
            parse_failed_units(text),
            vec!["pokoin-all-cardtrader-daily.service", "run-p1160974-i1160975.service"]
        );
    }

    #[test]
    fn transient_blocks() {
        let text = "Id=a.service\nTransient=yes\n\nId=b.service\nTransient=no\n\nTransient=yes\nId=c.service\n";
        assert_eq!(parse_transient(text), vec!["a.service", "c.service"]);
    }

    #[test]
    fn rows_split_tabs() {
        assert_eq!(rows("a\t1\n\nb\t2\n"), vec![vec!["a", "1"], vec!["b", "2"]]);
    }

    #[test]
    fn root_is_not_a_child_mount_but_has_free_space() {
        assert!(free_bytes(Path::new("/")).unwrap() > 0);
        assert!(!is_mountpoint(Path::new("/definitely/missing")));
    }

    #[test]
    fn output_timeout_succeeds_and_kills_slow_child() {
        let ok = output_timeout("sh", &["-c", "printf hello"], Duration::from_secs(5)).unwrap();
        assert_eq!(ok, "hello");

        let started = Instant::now();
        let err = output_timeout("sh", &["-c", "sleep 10"], Duration::from_millis(120))
            .unwrap_err()
            .to_string();
        assert!(err.contains("timed out"), "{err}");
        assert!(started.elapsed() < Duration::from_secs(3));
    }
}
