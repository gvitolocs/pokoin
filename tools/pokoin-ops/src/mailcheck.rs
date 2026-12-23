//! `mail-config-check`: install-time proof that this host can mail. It reads the same
//! files and the same keys as the real mail path (env::default_files, mail.rs) and
//! reports only key names and file paths, never a value.

use crate::{env, mail};
use anyhow::{anyhow, Result};
use std::path::PathBuf;

const RESEND_KEYS: &str = "POKOIN_UPTIME_RESEND_API_KEY or RESEND_API_KEY";

#[derive(Debug, PartialEq, Clone, Copy)]
enum State {
    Missing,
    Empty,
    Set,
    /// Set, but unfit to carry a login.
    Insecure,
}

fn state(key: &str) -> State {
    match std::env::var(key) {
        Err(_) => State::Missing,
        Ok(v) if v.trim().is_empty() => State::Empty,
        Ok(_) => State::Set,
    }
}

/// The JMAP base URL decides the transport, so it is only set when `mail::send_html` would use it.
fn jmap_url_state() -> State {
    match env::get(mail::JMAP_URL_KEY) {
        None => state(mail::JMAP_URL_KEY),
        Some(url) if mail::jmap_url_is_safe(&url) => State::Set,
        Some(_) => State::Insecure,
    }
}

/// A key the mail path also accepts under the uptime mailer's name: set when either is.
fn either(primary: &str, fallback: &str) -> State {
    match (state(primary), state(fallback)) {
        (State::Set, _) | (_, State::Set) => State::Set,
        (State::Empty, _) | (_, State::Empty) => State::Empty,
        _ => State::Missing,
    }
}

/// One problem line, and only the key name: `state` never returns a value.
fn report(out: &mut Vec<String>, looked_in: &str, key: &str, st: State) {
    match st {
        State::Missing => out.push(format!("missing: {key} (looked in: {looked_in})")),
        State::Empty => out.push(format!("empty: {key} (looked in: {looked_in})")),
        State::Set | State::Insecure => {}
    }
}

/// One line per problem; no values. The second item is the transport a clean host would use.
fn problems(looked_in: &str) -> (Vec<String>, &'static str) {
    let mut out = Vec::new();
    report(&mut out, looked_in, mail::FROM_KEY, state(mail::FROM_KEY));
    let (a, b) = (state(mail::TO_KEY), state(mail::TO_FALLBACK_KEY));
    if a != State::Set && b != State::Set {
        report(
            &mut out,
            looked_in,
            mail::TO_KEY,
            if a == State::Empty || b == State::Empty {
                State::Empty
            } else {
                State::Missing
            },
        );
    }
    let mut transport = "resend";
    // mail::send_html takes JMAP as soon as the base URL is set: that is the transport to prove.
    let url = jmap_url_state();
    if url == State::Insecure {
        out.push(format!(
            "insecure: {} must be an https URL (http only for this host) (looked in: {looked_in})",
            mail::JMAP_URL_KEY
        ));
    }
    if url == State::Set || url == State::Insecure {
        transport = "jmap";
        report(
            &mut out,
            looked_in,
            &format!("{} or {}", mail::JMAP_USER_KEY, mail::SMTP_USER_KEY),
            either(mail::JMAP_USER_KEY, mail::SMTP_USER_KEY),
        );
        report(
            &mut out,
            looked_in,
            &format!("{} or {}", mail::JMAP_PASS_KEY, mail::SMTP_PASS_KEY),
            either(mail::JMAP_PASS_KEY, mail::SMTP_PASS_KEY),
        );
    } else {
        let resend = either("POKOIN_UPTIME_RESEND_API_KEY", "RESEND_API_KEY");
        report(&mut out, looked_in, RESEND_KEYS, resend);
        // An operator who means to use our own Stalwart server must not be sent to Resend for it.
        if resend != State::Set {
            out.push(format!(
                "or: set {} with {} and {}, or with the {} {} pair of the same mailbox (looked in: {})",
                mail::JMAP_URL_KEY,
                mail::JMAP_USER_KEY,
                mail::JMAP_PASS_KEY,
                mail::SMTP_USER_KEY,
                mail::SMTP_PASS_KEY,
                looked_in
            ));
        }
    }
    (out, transport)
}

/// `env_files` empty: the host's default files, already loaded by main.
pub fn run(env_files: &[PathBuf]) -> Result<()> {
    let files = if env_files.is_empty() {
        env::default_files()
    } else {
        env_files.to_vec()
    };
    let looked_in = files
        .iter()
        .map(|p| p.display().to_string())
        .collect::<Vec<_>>()
        .join(", ");
    let (found, transport) = problems(&looked_in);
    if found.is_empty() {
        eprintln!("mail transport: {transport}");
        println!("mail config ok");
        return Ok(());
    }
    for line in &found {
        println!("{line}");
    }
    Err(anyhow!("mail config incomplete"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One test owns the process environment: it is shared by every test of this binary.
    fn with(vars: &[(&str, &str)]) -> (Vec<String>, &'static str) {
        let guard = crate::env::ENV_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        for key in [
            mail::FROM_KEY,
            mail::TO_KEY,
            mail::TO_FALLBACK_KEY,
            mail::JMAP_URL_KEY,
            mail::JMAP_USER_KEY,
            mail::JMAP_PASS_KEY,
            mail::SMTP_USER_KEY,
            mail::SMTP_PASS_KEY,
            "POKOIN_UPTIME_RESEND_API_KEY",
            "RESEND_API_KEY",
        ] {
            std::env::remove_var(key);
        }
        for (key, value) in vars {
            std::env::set_var(key, value);
        }
        let out = problems("fixture");
        drop(guard);
        out
    }

    const KEYS: &[(&str, &str)] = &[
        (mail::FROM_KEY, "from"),
        (mail::TO_KEY, "to"),
        ("RESEND_API_KEY", "key"),
    ];

    #[test]
    fn a_resend_key_is_the_transport_of_record() {
        let (found, transport) = with(KEYS);
        assert!(found.is_empty(), "{found:?}");
        assert_eq!(transport, "resend");
    }

    #[test]
    fn no_transport_at_all_names_the_keys_of_both_transports() {
        let (found, _) = with(&[(mail::FROM_KEY, "from"), (mail::TO_KEY, "to")]);
        assert_eq!(found.len(), 2, "{found:?}");
        assert!(
            found[0].starts_with(&format!("missing: {RESEND_KEYS} (looked in: fixture")),
            "{}",
            found[0]
        );
        // The line that follows names the primary transport, not only the provider it replaced.
        assert!(
            found[1].starts_with(&format!(
                "or: set {} with {} and {}",
                mail::JMAP_URL_KEY,
                mail::JMAP_USER_KEY,
                mail::JMAP_PASS_KEY
            )),
            "{}",
            found[1]
        );
        assert!(!found[1].contains("https://"), "{}", found[1]);
    }

    #[test]
    fn jmap_is_proved_before_the_resend_key_it_replaces() {
        let (found, transport) = with(&[
            (mail::FROM_KEY, "from"),
            (mail::TO_KEY, "to"),
            (mail::JMAP_URL_KEY, "https://mail.pokoin.com"),
            (mail::JMAP_USER_KEY, "user"),
            (mail::JMAP_PASS_KEY, "pass"),
        ]);
        assert!(found.is_empty(), "{found:?}");
        assert_eq!(transport, "jmap");

        // The uptime mailer's SMTP keys are the credentials of the same mailbox.
        let (found, transport) = with(&[
            (mail::FROM_KEY, "from"),
            (mail::TO_KEY, "to"),
            (mail::JMAP_URL_KEY, "https://mail.pokoin.com"),
            (mail::SMTP_USER_KEY, "user"),
            (mail::SMTP_PASS_KEY, "pass"),
        ]);
        assert!(found.is_empty(), "{found:?}");
        assert_eq!(transport, "jmap");
    }

    #[test]
    fn jmap_without_a_password_never_falls_back_to_resend() {
        let (found, transport) = with(&[
            (mail::FROM_KEY, "from"),
            (mail::TO_KEY, "to"),
            (mail::JMAP_URL_KEY, "https://mail.pokoin.com"),
            (mail::JMAP_USER_KEY, "user"),
            ("RESEND_API_KEY", "key"),
        ]);
        assert_eq!(transport, "jmap");
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(
            found[0].contains(mail::JMAP_PASS_KEY) && found[0].contains(mail::SMTP_PASS_KEY),
            "{}",
            found[0]
        );
    }

    #[test]
    fn a_jmap_url_over_plaintext_is_insecure_not_missing() {
        let (found, transport) = with(&[
            (mail::FROM_KEY, "from"),
            (mail::TO_KEY, "to"),
            (mail::JMAP_URL_KEY, "http://mail.pokoin.com"),
            (mail::JMAP_USER_KEY, "user"),
            (mail::JMAP_PASS_KEY, "pass"),
        ]);
        assert_eq!(transport, "jmap");
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(
            found[0].starts_with(&format!("insecure: {}", mail::JMAP_URL_KEY)),
            "{}",
            found[0]
        );
    }

    #[test]
    fn an_empty_resend_key_is_still_empty_with_a_jmap_url_missing() {
        let (found, _) = with(&[
            (mail::FROM_KEY, "from"),
            (mail::TO_KEY, "to"),
            ("POKOIN_UPTIME_RESEND_API_KEY", "  "),
        ]);
        assert_eq!(found.len(), 2, "{found:?}");
        assert!(
            found[0].starts_with(&format!("empty: {RESEND_KEYS}")),
            "{}",
            found[0]
        );
    }
}
