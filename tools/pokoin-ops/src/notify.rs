//! `notify-unit`: run by pokoin-notify@.service from an OnFailure= drop-in. Mails the
//! unit's state and journal tail, and pings the unit's dead-man check /fail as a second,
//! independent path. A per-unit cooldown keeps a job that fails every few minutes from
//! flooding the inbox; the next mail says how many failures were folded in.
//! Every failure is also pushed to the Secretary app (`/v1/notify`, deduplicated there by
//! `<host>:unit:<unit>`, the same key the sentinel uses); that push never fails the command.

use crate::{digest, env, hc, mail, ops_policy, secretary, sys};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::time::Duration;

const SYSTEMCTL_TIMEOUT: Duration = Duration::from_secs(10);
const JOURNALCTL_TIMEOUT: Duration = Duration::from_secs(15);
const DEFAULT_JOURNAL_LOOKBACK_S: u64 = 3600;
const MAX_JOURNAL_LOOKBACK_S: u64 = 86_400;

#[derive(Default, Serialize, Deserialize, Debug, PartialEq)]
pub struct UnitState {
    pub last_mail: i64,
    pub suppressed: u32,
}

#[derive(Debug, PartialEq)]
pub enum Decision {
    Send { folded: u32 },
    Suppress,
}

pub fn decide(state: &UnitState, now: i64, cooldown_s: i64) -> Decision {
    if state.last_mail > 0 && now - state.last_mail < cooldown_s {
        Decision::Suppress
    } else {
        Decision::Send { folded: state.suppressed }
    }
}

/// No filter means the original delivery path, even during boot or shutdown.
pub fn immediate(unit: &str, regex: Option<&regex::Regex>, manager: &str, uptime: f64, grace_s: f64) -> bool {
    match regex {
        None => true,
        Some(re) => manager.trim() != "stopping" && uptime >= grace_s && re.is_match(unit),
    }
}

/// is-system-running returns nonzero for "stopping"; keep stdout regardless.
fn manager_state(user: bool) -> String {
    let mut cmd = std::process::Command::new("systemctl");
    if user {
        cmd.arg("--user");
    }
    cmd.arg("is-system-running").output()
        .map(|out| String::from_utf8_lossy(&out.stdout).into_owned()).unwrap_or_default()
}

fn state_path(unit: &str) -> PathBuf {
    let safe: String = unit.chars().map(|c| if c.is_ascii_alphanumeric() || c == '.' || c == '-' { c } else { '_' }).collect();
    env::state_dir().join("notify").join(format!("{safe}.json"))
}

pub fn run(unit: &str, user: bool) -> Result<()> {
    let mut pushed = None;
    let out = mail_and_ping(unit, user, &mut pushed);
    if let Some((result, journal)) = pushed {
        push(unit, &result, &journal);
    }
    out
}

/// The Secretary push body: the result and the last few journal lines.
pub fn push_body(unit: &str, host: &str, result: &str, journal: &str) -> String {
    let tail: Vec<&str> = journal.lines().filter(|l| !l.trim().is_empty()).collect();
    let tail = tail[tail.len().saturating_sub(6)..].join("\n");
    format!("{unit} on {host} failed ({result}).\n\n{tail}")
}

fn push(unit: &str, result: &str, journal: &str) {
    let host = env::hostname();
    let name = unit.strip_suffix(".service").unwrap_or(unit);
    let client = secretary::Client::from_env();
    let title = format!("{host}: {name} failed");
    if let Err(err) = client.notify(&title, &push_body(unit, &host, result, journal), &format!("{host}:unit:{unit}")) {
        secretary::log_err("notify", &err);
    }
}

fn mail_and_ping(unit: &str, user: bool, pushed: &mut Option<(String, String)>) -> Result<()> {
    let now = chrono::Utc::now().timestamp();
    let cooldown = env::get_num("POKOIN_NOTIFY_COOLDOWN_S", 3 * 3600i64);
    let path = state_path(unit);
    let mut state: UnitState = std::fs::read(&path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();

    let scope: &[&str] = if user { &["--user"] } else { &[] };
    let mut show_args = scope.to_vec();
    show_args.extend([
        "show", unit, "--no-pager",
        "-p", "Description", "-p", "Result", "-p", "ExecMainCode", "-p", "ExecMainStatus",
        "-p", "ActiveEnterTimestamp", "-p", "InactiveEnterTimestamp", "-p", "NRestarts",
    ]);
    let show = sys::output_timeout("systemctl", &show_args, SYSTEMCTL_TIMEOUT)
        .unwrap_or_else(|e| format!("systemctl show failed: {e}\n"));
    let result = show
        .lines()
        .find_map(|l| l.strip_prefix("Result="))
        .unwrap_or("unknown")
        .to_string();
    let regex = env::immediate_regex_with_extras("POKOIN_NOTIFY_IMMEDIATE");
    if let Some(re) = &regex {
        let manager = manager_state(user);
        let uptime = std::fs::read_to_string("/proc/uptime").ok()
            .and_then(|s| s.split_whitespace().next()?.parse::<f64>().ok()).unwrap_or(f64::INFINITY);
        let grace = env::get_num("POKOIN_NOTIFY_BOOT_GRACE_S", 600.0);
        if !immediate(unit, Some(re), &manager, uptime, grace) {
            digest::record("unit", &format!("unit.{}.{unit}", if user { "user" } else { "system" }), "CRIT", &result);
            return Ok(());
        }
    }
    let lines = env::get_or("POKOIN_NOTIFY_JOURNAL_LINES", "80");
    let lookback_s = env::get_num("POKOIN_NOTIFY_JOURNAL_LOOKBACK_S", DEFAULT_JOURNAL_LOOKBACK_S)
        .clamp(60, MAX_JOURNAL_LOOKBACK_S);
    let since_ts = ops_policy::bounded_lookback_since(u64::try_from(now).unwrap_or(0), 0, lookback_s);
    let since_arg = format!("@{since_ts}");
    let mut journal_args = scope.to_vec();
    journal_args.extend(["-u", unit, "--since", &since_arg, "-n", &lines, "--no-pager", "-o", "short-iso"]);
    let journal = sys::output_timeout("journalctl", &journal_args, JOURNALCTL_TIMEOUT)
        .unwrap_or_else(|e| format!("journalctl failed: {e}\n"));
    *pushed = Some((result.clone(), journal.clone()));

    let slug = hc::slug_for_unit(&hc::host_prefix(), unit);
    let hc_ok = match hc::ping_existing(&slug, hc::Kind::Fail, &mail::truncate(&journal, 8_000)) {
        Ok(pinged) => pinged,
        Err(err) => {
            eprintln!("{err:#}");
            false
        }
    };

    match decide(&state, now, cooldown) {
        Decision::Suppress => {
            state.suppressed += 1;
            eprintln!("{unit} failed again; mail suppressed (cooldown {cooldown}s, {} folded)", state.suppressed);
            save(&path, &state);
            Ok(())
        }
        Decision::Send { folded } => {
            let mut body = format!("{unit} on {} failed ({result}).\n\n", env::hostname());
            if folded > 0 {
                body.push_str(&format!(
                    "{folded} earlier failure(s) of this unit in the last {} h were not mailed.\n\n",
                    cooldown / 3600
                ));
            }
            body.push_str(&show);
            body.push_str("\n--- journal ---\n");
            body.push_str(&journal);
            let html = crate::mail_html::render_unit_failure_html(
                unit,
                &result,
                folded,
                cooldown / 3600,
                &show,
                &journal,
                &env::hostname(),
                now,
            );
            let sent = mail::send_html(
                &mail::subject_icon("💥", &format!("{unit} failed ({result})")),
                &body,
                &html,
            );
            match sent {
                Ok(()) => {
                    state = UnitState { last_mail: now, suppressed: 0 };
                    save(&path, &state);
                    Ok(())
                }
                // The /fail ping already alerted through healthchecks; still report the mail error.
                Err(err) if hc_ok => {
                    eprintln!("mail failed, healthchecks /fail delivered: {err:#}");
                    Ok(())
                }
                Err(err) => Err(err),
            }
        }
    }
}

fn save(path: &PathBuf, state: &UnitState) {
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(bytes) = serde_json::to_vec(state) {
        let _ = std::fs::write(path, bytes);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn immediate_filter_respects_boot_shutdown_and_legacy() {
        let re = regex::Regex::new("^critical").unwrap();
        assert!(immediate("critical.service", Some(&re), "running", 600.0, 600.0));
        assert!(!immediate("tunnel.service", Some(&re), "running", 900.0, 600.0));
        assert!(!immediate("critical.service", Some(&re), "stopping\n", 900.0, 600.0));
        assert!(!immediate("critical.service", Some(&re), "running", 599.9, 600.0));
        assert!(immediate("tunnel.service", None, "stopping", 1.0, 600.0));
    }

    #[test]
    fn cooldown_folds_repeat_failures() {
        let fresh = UnitState::default();
        assert_eq!(decide(&fresh, 1000, 600), Decision::Send { folded: 0 });
        let recent = UnitState { last_mail: 900, suppressed: 2 };
        assert_eq!(decide(&recent, 1000, 600), Decision::Suppress);
        assert_eq!(decide(&recent, 1500, 600), Decision::Send { folded: 2 });
    }

    #[test]
    fn push_body_has_result_and_journal_tail() {
        let journal = (1..=10).map(|i| format!("line {i}")).collect::<Vec<_>>().join("\n");
        let b = push_body("poko-shorts.service", "nezopt", "exit-code", &journal);
        assert!(b.starts_with("poko-shorts.service on nezopt failed (exit-code).\n\nline 5\n"), "{b}");
        assert!(b.ends_with("line 10"));
    }

    #[test]
    fn state_file_name_is_safe() {
        let p = state_path("pokoin-rust-job@search-delta.service");
        assert!(p.ends_with("notify/pokoin-rust-job_search-delta.service.json"), "{}", p.display());
    }
}
