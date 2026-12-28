//! Host-local env files (KEY=VALUE). Values already in the process environment win,
//! so a systemd Environment= line overrides the file.

use std::path::{Path, PathBuf};

/// Tests that mutate the process environment take this so they cannot race each other.
#[cfg(test)]
pub static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

pub fn home() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/root"))
}

/// The uptime mailer's env files first (they hold the Resend key), then alerts.env.
pub fn default_files() -> Vec<PathBuf> {
    let h = home();
    vec![
        PathBuf::from("/etc/pokoin/uptime-mail.env"),
        PathBuf::from("/etc/pokoin/alerts.env"),
        h.join(".config/pokoin/uptime-mail.env"),
        h.join(".config/pokoin/alerts.env"),
    ]
}

pub fn parse(text: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let line = line.strip_prefix("export ").unwrap_or(line);
        let Some((key, value)) = line.split_once('=') else { continue };
        let key = key.trim();
        if key.is_empty() || !key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            continue;
        }
        let value = value.trim();
        let value = if value.len() >= 2
            && ((value.starts_with('"') && value.ends_with('"'))
                || (value.starts_with('\'') && value.ends_with('\'')))
        {
            &value[1..value.len() - 1]
        } else {
            value
        };
        out.push((key.to_string(), value.to_string()));
    }
    out
}

/// Called once at startup, before any thread exists.
pub fn load(paths: &[PathBuf]) {
    for path in paths {
        load_file(path);
    }
}

fn load_file(path: &Path) {
    let Ok(text) = std::fs::read_to_string(path) else { return };
    for (key, value) in parse(&text) {
        if std::env::var_os(&key).is_none() {
            std::env::set_var(key, value);
        }
    }
}

pub fn get(key: &str) -> Option<String> {
    std::env::var(key).ok().map(|v| v.trim().to_string()).filter(|v| !v.is_empty())
}

pub fn get_or(key: &str, default: &str) -> String {
    get(key).unwrap_or_else(|| default.to_string())
}

pub fn get_num<T: std::str::FromStr>(key: &str, default: T) -> T {
    get(key).and_then(|v| v.parse().ok()).unwrap_or(default)
}

pub fn hostname() -> String {
    std::fs::read_to_string("/proc/sys/kernel/hostname")
        .map(|s| s.trim().to_string())
        .ok()
        .filter(|s| !s.is_empty())
        .or_else(|| get("HOSTNAME"))
        .unwrap_or_else(|| "unknown-host".into())
}

/// Root keeps state in /var/lib; a user unit in ~/.local/state.
pub fn state_dir() -> PathBuf {
    if let Some(dir) = get("POKOIN_OPS_STATE_DIR") {
        return PathBuf::from(dir);
    }
    if unsafe { libc::geteuid() } == 0 {
        PathBuf::from("/var/lib/pokoin-ops")
    } else {
        home().join(".local/state/pokoin-ops")
    }
}

/// Invalid immediate filters retain the legacy delivery path.
pub fn immediate_regex(key: &str) -> Option<regex::Regex> {
    parse_immediate_regex(key, std::env::var(key).ok().as_deref())
}

fn parse_immediate_regex(key: &str, value: Option<&str>) -> Option<regex::Regex> {
    match regex::Regex::new(value?) {
        Ok(re) => Some(re),
        Err(err) => {
            eprintln!("{key}: invalid regex; keeping legacy alerts: {err}");
            None
        }
    }
}

/// The immediate filter of `base_key` with every `<base_key>_EXTRA` / `<base_key>_EXTRA_*`
/// value unioned into it. A drop-in that adds patterns must never have to repeat, and so never
/// silently drops, what the host's `alerts.env` already lists.
///
/// With `base_key` unset this is `None`: no filter, the legacy path of alerting on everything.
/// An invalid base keeps that legacy path too. An invalid extra is logged and skipped on its
/// own, so one broken drop-in cannot switch the whole working filter off.
pub fn immediate_regex_with_extras(base_key: &str) -> Option<regex::Regex> {
    // The legacy reader *is* the base: with the key unset, or with an invalid base regex, it says
    // `None` and the caller keeps the path of alerting on everything. Extras never change that.
    let re = immediate_regex(base_key)?;
    let extras = extra_values(base_key);
    if extras.is_empty() {
        return Some(re);
    }
    let mut valid = Vec::new();
    for (key, value) in &extras {
        if regex::Regex::new(value).is_ok() {
            valid.push(value.as_str());
        } else {
            eprintln!("{key}: invalid regex; skipped, the rest of the immediate filter stands");
        }
    }
    // The merge only ever adds alternatives of already-validated patterns, but a filter that
    // cannot compile must not replace the working base one.
    match std::env::var(base_key)
        .ok()
        .as_deref()
        .and_then(|base| merge_and_compile(base, &valid))
    {
        Some(merged) => Some(merged),
        None => {
            eprintln!("{base_key}: merged immediate filter does not compile; using the base alone");
            Some(re)
        }
    }
}

fn merge_and_compile(base: &str, extras: &[&str]) -> Option<regex::Regex> {
    let merged = crate::ops_policy::merge_immediate_patterns(Some(base), extras)?;
    regex::Regex::new(&merged).ok()
}

/// `<base_key>_EXTRA` and every `<base_key>_EXTRA_<SUFFIX>`, in key order, empty values dropped.
/// Uses `vars_os` instead of `vars` so a non-UTF-8 variable anywhere in the process environment
/// can never panic the alert path (`pokoin-notify` / `pokoin-sentinel`).
fn extra_values(base_key: &str) -> Vec<(String, String)> {
    let exact = format!("{base_key}_EXTRA");
    let prefix = format!("{base_key}_EXTRA_");
    let mut out: Vec<(String, String)> = std::env::vars_os()
        .filter_map(|(raw_k, raw_v)| {
            let key = raw_k.into_string().ok()?;
            if key != exact && !key.starts_with(&prefix) {
                return None;
            }
            match raw_v.into_string() {
                Ok(value) if !value.trim().is_empty() => Some((key, value)),
                Ok(_) => None,
                Err(_) => {
                    eprintln!("{key}: non-UTF-8 value; skipped, the rest of the immediate filter stands");
                    None
                }
            }
        })
        .collect();
    out.sort();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: &str = "POKOIN_SENTINEL_IMMEDIATE";
    /// Every name `with_env` clears before a test sets its own.
    const EXTRA_KEYS: [&str; 6] = [
        "POKOIN_SENTINEL_IMMEDIATE_EXTRA",
        "POKOIN_SENTINEL_IMMEDIATE_EXTRA_PODS",
        "POKOIN_SENTINEL_IMMEDIATE_EXTRA_MARKETPLACE",
        "POKOIN_SENTINEL_IMMEDIATE_EXTRA_BAD",
        "POKOIN_SENTINEL_IMMEDIATE_EXTRA_A",
        "POKOIN_SENTINEL_IMMEDIATE_EXTRA_Z",
    ];

    /// One test owns the process environment: it is shared by every test of this binary.
    fn with_env<T>(vars: &[(&str, &str)], f: impl FnOnce() -> T) -> T {
        let guard = ENV_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        for key in EXTRA_KEYS.iter().chain(std::iter::once(&BASE)) {
            std::env::remove_var(key);
        }
        for (key, value) in vars {
            std::env::set_var(key, value);
        }
        let out = f();
        for key in EXTRA_KEYS.iter().chain(std::iter::once(&BASE)) {
            std::env::remove_var(key);
        }
        drop(guard);
        out
    }

    #[test]
    fn extras_union_into_the_base_and_keep_its_matches() {
        let matched = with_env(
            &[
                (BASE, "^disk\\.|^replication\\.|^expected\\."),
                ("POKOIN_SENTINEL_IMMEDIATE_EXTRA", "^writer-run\\."),
                (
                    "POKOIN_SENTINEL_IMMEDIATE_EXTRA_PODS",
                    "^pods\\.(no-ready|restarted|over-memory)",
                ),
                (
                    "POKOIN_SENTINEL_IMMEDIATE_EXTRA_MARKETPLACE",
                    "^marketplace\\.web$",
                ),
            ],
            || {
                let re = immediate_regex_with_extras(BASE).expect("base set");
                [
                    "disk./",
                    "replication.lag",
                    "expected.user.foo",
                    "writer-run.x",
                    "pods.no-ready",
                    "marketplace.web",
                ]
                .iter()
                .map(|k| (k.to_string(), re.is_match(k)))
                .collect::<Vec<_>>()
            },
        );
        assert_eq!(
            matched,
            vec![
                ("disk./".to_string(), true),
                ("replication.lag".to_string(), true),
                ("expected.user.foo".to_string(), true),
                ("writer-run.x".to_string(), true),
                ("pods.no-ready".to_string(), true),
                ("marketplace.web".to_string(), true),
            ],
            "every base and extra pattern still matches"
        );
        assert!(!with_env(
            &[
                (BASE, "^disk\\."),
                ("POKOIN_SENTINEL_IMMEDIATE_EXTRA_PODS", "^pods\\.")
            ],
            || {
                immediate_regex_with_extras(BASE)
                    .unwrap()
                    .is_match("api.errors")
            }
        ));
    }

    #[test]
    fn an_unset_base_stays_mail_all_even_with_extras() {
        assert!(with_env(
            &[("POKOIN_SENTINEL_IMMEDIATE_EXTRA_PODS", "^pods\\.")],
            || immediate_regex_with_extras(BASE)
        )
        .is_none());
        // Same for the legacy reader: no base means no filter, not an empty one.
        assert!(with_env(
            &[("POKOIN_SENTINEL_IMMEDIATE_EXTRA_PODS", "^pods\\.")],
            || immediate_regex(BASE)
        )
        .is_none());
    }

    #[test]
    fn an_invalid_extra_is_skipped_alone() {
        let got = with_env(
            &[
                (BASE, "^disk\\."),
                ("POKOIN_SENTINEL_IMMEDIATE_EXTRA_PODS", "^pods\\."),
                ("POKOIN_SENTINEL_IMMEDIATE_EXTRA_BAD", "(unbalanced"),
            ],
            || {
                let re = immediate_regex_with_extras(BASE).expect("the base stands");
                (
                    re.is_match("disk./"),
                    re.is_match("pods.no-ready"),
                    re.is_match("api.errors"),
                )
            },
        );
        assert_eq!(
            got,
            (true, true, false),
            "the bad extra is dropped, the good ones are not"
        );
        // An invalid base keeps the legacy path (no filter), as before.
        assert!(
            with_env(&[(BASE, "(unbalanced")], || immediate_regex_with_extras(
                BASE
            ))
            .is_none()
        );
    }

    #[test]
    fn an_empty_base_matches_every_key_and_extras_do_not_narrow_it() {
        let matched = with_env(
            &[
                (BASE, ""),
                ("POKOIN_SENTINEL_IMMEDIATE_EXTRA_PODS", "^pods\\."),
            ],
            || {
                let re = immediate_regex_with_extras(BASE).expect("empty base is a filter");
                (re.is_match("api.errors"), re.is_match("pods.no-ready"))
            },
        );
        assert_eq!(matched, (true, true));
    }

    #[test]
    fn extras_are_taken_in_key_order_so_the_merge_is_deterministic() {
        let merged = with_env(
            &[
                (BASE, "b"),
                ("POKOIN_SENTINEL_IMMEDIATE_EXTRA_Z", "z"),
                ("POKOIN_SENTINEL_IMMEDIATE_EXTRA_A", "a"),
                ("POKOIN_SENTINEL_IMMEDIATE_EXTRA", "m"),
            ],
            || {
                extra_values(BASE)
                    .into_iter()
                    .map(|(k, _)| k)
                    .collect::<Vec<_>>()
            },
        );
        assert_eq!(
            merged,
            vec![
                "POKOIN_SENTINEL_IMMEDIATE_EXTRA".to_string(),
                "POKOIN_SENTINEL_IMMEDIATE_EXTRA_A".to_string(),
                "POKOIN_SENTINEL_IMMEDIATE_EXTRA_Z".to_string(),
            ]
        );
    }

    #[cfg(unix)]
    #[test]
    fn non_utf8_env_vars_never_panic_immediate_filter() {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt;
        let _guard = ENV_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let bad_val = OsStr::from_bytes(&[0xff, 0xfe]);
        std::env::set_var("POKOIN_NON_UTF8_UNRELATED", bad_val);
        std::env::set_var("POKOIN_SENTINEL_IMMEDIATE_EXTRA_NONUTF8", bad_val);
        std::env::set_var(BASE, "^disk\\.");
        std::env::set_var("POKOIN_SENTINEL_IMMEDIATE_EXTRA_PODS", "^pods\\.");
        let re = immediate_regex_with_extras(BASE).expect("valid base + valid extra survive");
        assert!(re.is_match("disk./"));
        assert!(re.is_match("pods.no-ready"));
        assert!(!re.is_match("api.errors"));
        std::env::remove_var("POKOIN_NON_UTF8_UNRELATED");
        std::env::remove_var("POKOIN_SENTINEL_IMMEDIATE_EXTRA_NONUTF8");
        std::env::remove_var("POKOIN_SENTINEL_IMMEDIATE_EXTRA_PODS");
        std::env::remove_var(BASE);
    }

    #[test]
    fn invalid_immediate_regex_keeps_legacy_behavior() {
        assert!(parse_immediate_regex("TEST", None).is_none());
        assert!(parse_immediate_regex("TEST", Some("[")).is_none());
        assert!(parse_immediate_regex("TEST", Some("")).unwrap().is_match("anything"));
        assert!(parse_immediate_regex("TEST", Some("^critical")).unwrap().is_match("critical.service"));
    }

    #[test]
    fn parses_quotes_comments_and_export() {
        let got = parse(
            "# comment\nRESEND_API_KEY=\"re_123\"\nexport A='b c'\n  \nBAD LINE\nX=1=2\n-bad=1\n",
        );
        assert_eq!(
            got,
            vec![
                ("RESEND_API_KEY".into(), "re_123".into()),
                ("A".into(), "b c".into()),
                ("X".into(), "1=2".into()),
            ]
        );
    }
}
