//! `pokoin-ops mail-config-check` against fixture env files holding marker values.
//! The process environment is cleared so only the fixture files are read.

use std::process::{Command, Output};

const FROM_MARK: &str = "marker-from-value-7731";
const TO_MARK: &str = "marker-to-value-5519";
const SECRET_MARK: &str = "marker-secret-value-2288";
const RESEND_MARK: &str = "marker-resend-value-9046";

/// Both addresses plus the fallback transport: what a host must hold to be able to mail.
fn resend_fixture() -> String {
    format!("POKOIN_ALERT_MAIL_FROM={FROM_MARK}\nPOKOIN_ALERT_MAIL_TO={TO_MARK}\nRESEND_API_KEY={RESEND_MARK}\n")
}

fn check(files: &[&str]) -> (Output, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_pokoin-ops"));
    cmd.env_clear()
        .env("HOME", dir.path())
        .arg("mail-config-check");
    for (i, body) in files.iter().enumerate() {
        let p = dir.path().join(format!("fixture{i}.env"));
        std::fs::write(&p, body).unwrap();
        cmd.arg("--env-file").arg(p);
    }
    (cmd.output().unwrap(), dir)
}

fn text(o: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

fn no_markers(o: &Output) {
    let t = text(o);
    assert!(
        !t.contains(FROM_MARK)
            && !t.contains(TO_MARK)
            && !t.contains(SECRET_MARK)
            && !t.contains(RESEND_MARK),
        "a value leaked: {t}"
    );
}

fn stdout_of(o: &Output) -> &str {
    std::str::from_utf8(&o.stdout).unwrap()
}

#[test]
fn both_keys_present_is_ok() {
    let (o, _d) = check(&[&resend_fixture()]);
    assert!(o.status.success(), "{}", text(&o));
    assert_eq!(stdout_of(&o).trim(), "mail config ok");
    assert!(text(&o).contains("mail transport: resend"), "{}", text(&o));
    no_markers(&o);
}

#[test]
fn keys_may_come_from_separate_files() {
    let (o, _d) = check(&[
        &format!("POKOIN_ALERT_MAIL_FROM={FROM_MARK}\nRESEND_API_KEY={RESEND_MARK}\n"),
        &format!("POKOIN_ALERT_MAIL_TO={TO_MARK}\n"),
    ]);
    assert!(o.status.success(), "{}", text(&o));
    no_markers(&o);
}

#[test]
fn our_own_mail_server_needs_no_resend_key() {
    let (o, _d) = check(&[&format!(
        "POKOIN_ALERT_MAIL_FROM={FROM_MARK}\nPOKOIN_ALERT_MAIL_TO={TO_MARK}\n\
         POKOIN_ALERT_MAIL_JMAP_URL=https://mail.pokoin.com\n\
         POKOIN_ALERT_MAIL_USER=no-reply@pokoin.com\nPOKOIN_ALERT_MAIL_PASS={SECRET_MARK}\n"
    )]);
    assert!(o.status.success(), "{}", text(&o));
    assert_eq!(stdout_of(&o).trim(), "mail config ok");
    assert!(text(&o).contains("mail transport: jmap"), "{}", text(&o));
    assert!(!text(&o).contains("RESEND_API_KEY"), "{}", text(&o));
    no_markers(&o);
}

#[test]
fn the_transport_may_be_proved_by_the_smtp_keys_of_the_same_mailbox() {
    let (o, _d) = check(&[&format!(
        "POKOIN_ALERT_MAIL_FROM={FROM_MARK}\nPOKOIN_ALERT_MAIL_TO={TO_MARK}\n\
         POKOIN_ALERT_MAIL_JMAP_URL=https://mail.pokoin.com\n\
         POKOIN_UPTIME_SMTP_USER=no-reply@pokoin.com\nPOKOIN_UPTIME_SMTP_PASS={SECRET_MARK}\n"
    )]);
    assert!(o.status.success(), "{}", text(&o));
    no_markers(&o);
}

/// A JMAP URL selects our server even when a Resend key sits in the same file: a half-configured
/// server must fail loudly, not mail quietly through the provider it was meant to replace.
#[test]
fn jmap_without_a_password_never_falls_back_to_the_resend_key() {
    let (o, _d) = check(&[&format!(
        "{JMAP}{user}RESEND_API_KEY={RESEND_MARK}\n",
        JMAP = "POKOIN_ALERT_MAIL_JMAP_URL=https://mail.pokoin.com\n",
        user = "POKOIN_ALERT_MAIL_USER=no-reply@pokoin.com\n"
    )]);
    assert!(!o.status.success());
    let t = text(&o);
    assert!(
        t.contains("missing: POKOIN_ALERT_MAIL_PASS or POKOIN_UPTIME_SMTP_PASS"),
        "{t}"
    );
    assert!(!t.contains("mail config ok"), "{t}");
    no_markers(&o);
}

#[test]
fn a_jmap_url_over_plaintext_is_refused() {
    let (o, _d) = check(&[&format!(
        "POKOIN_ALERT_MAIL_FROM={FROM_MARK}\nPOKOIN_ALERT_MAIL_TO={TO_MARK}\n\
         POKOIN_ALERT_MAIL_JMAP_URL=http://mail.pokoin.com\n\
         POKOIN_ALERT_MAIL_USER=no-reply@pokoin.com\nPOKOIN_ALERT_MAIL_PASS={SECRET_MARK}\n"
    )]);
    assert!(!o.status.success());
    let t = text(&o);
    assert!(
        t.contains("insecure: POKOIN_ALERT_MAIL_JMAP_URL must be an https URL"),
        "{t}"
    );
    no_markers(&o);
}

#[test]
fn sender_missing_fails_and_names_the_key() {
    let (o, d) = check(&[&format!(
        "POKOIN_ALERT_MAIL_TO={TO_MARK}\nRESEND_API_KEY={RESEND_MARK}\n"
    )]);
    assert!(!o.status.success());
    let t = text(&o);
    assert!(
        t.contains("missing: POKOIN_ALERT_MAIL_FROM (looked in: "),
        "{t}"
    );
    assert!(
        t.contains(&d.path().join("fixture0.env").display().to_string()),
        "{t}"
    );
    assert!(!t.contains("POKOIN_ALERT_MAIL_TO"), "{t}");
    assert!(!t.contains("RESEND_API_KEY"), "{t}");
    no_markers(&o);
}

#[test]
fn recipient_missing_fails_and_names_the_key() {
    let (o, _d) = check(&[&format!(
        "POKOIN_ALERT_MAIL_FROM={FROM_MARK}\nRESEND_API_KEY={RESEND_MARK}\n"
    )]);
    assert!(!o.status.success());
    let t = text(&o);
    assert!(
        t.contains("missing: POKOIN_ALERT_MAIL_TO (looked in: "),
        "{t}"
    );
    assert!(!t.contains("POKOIN_ALERT_MAIL_FROM"), "{t}");
    no_markers(&o);
}

#[test]
fn both_missing_reports_both() {
    let (o, _d) = check(&["# nothing here\n"]);
    assert!(!o.status.success());
    let t = text(&o);
    assert!(t.contains("missing: POKOIN_ALERT_MAIL_FROM"), "{t}");
    assert!(t.contains("missing: POKOIN_ALERT_MAIL_TO"), "{t}");
}

/// Addresses alone cannot mail: one transport has to be configured, and the keys that would
/// provide it are named so the operator has one thing to fix, not a guess.
#[test]
fn no_transport_names_the_keys_that_would_fix_it() {
    let (o, _d) = check(&[&format!(
        "POKOIN_ALERT_MAIL_FROM={FROM_MARK}\nPOKOIN_ALERT_MAIL_TO={TO_MARK}\n"
    )]);
    assert!(!o.status.success());
    let t = text(&o);
    assert!(
        t.contains("missing: POKOIN_UPTIME_RESEND_API_KEY or RESEND_API_KEY"),
        "{t}"
    );
    assert!(
        t.contains("POKOIN_ALERT_MAIL_JMAP_URL"),
        "the primary transport is not suggested: {t}"
    );
    no_markers(&o);
}

#[test]
fn empty_values_are_reported_as_empty() {
    let (o, _d) = check(&["POKOIN_ALERT_MAIL_FROM=\nPOKOIN_ALERT_MAIL_TO=\"  \"\n"]);
    assert!(!o.status.success());
    let t = text(&o);
    assert!(t.contains("empty: POKOIN_ALERT_MAIL_FROM"), "{t}");
    assert!(t.contains("empty: POKOIN_ALERT_MAIL_TO"), "{t}");
}

#[test]
fn recipient_through_the_fallback_key_is_ok() {
    let (o, _d) = check(&[&format!(
        "POKOIN_ALERT_MAIL_FROM={FROM_MARK}\nPOKOIN_UPTIME_MAIL_TO={TO_MARK}\nRESEND_API_KEY={RESEND_MARK}\n"
    )]);
    assert!(o.status.success(), "{}", text(&o));
    assert_eq!(stdout_of(&o).trim(), "mail config ok");
    no_markers(&o);
}

#[test]
fn help_shows_no_values() {
    let out = Command::new(env!("CARGO_BIN_EXE_pokoin-ops"))
        .env_clear()
        .args(["mail-config-check", "--help"])
        .output()
        .unwrap();
    assert!(out.status.success());
    assert!(!String::from_utf8_lossy(&out.stdout).contains('@'));
}
