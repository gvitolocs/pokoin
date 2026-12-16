//! Colorful, icon-rich inline-CSS HTML email renderer for Pokoin operational alerts.
//! Uses 100% inline CSS and table layout with CSS status dots and colored subsystem
//! icon badges so Gmail (web, iOS, Android), Apple Mail, and Linux clients all render
//! crisp colors and icons with zero missing-emoji tofu boxes.

use crate::sentinel::{AlertState, Event, EventKind, Sev};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, Default)]
pub struct SummaryCounts {
    pub ok: usize,
    pub warn: usize,
    pub crit: usize,
}

pub fn escape_html(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}

/// Returns (short_tag, glyph, bg_hex, fg_hex) for a check key's subsystem badge.
pub fn category_badge(key: &str) -> (&'static str, &'static str, &'static str, &'static str) {
    let k = key.to_ascii_lowercase();
    if k.starts_with("pods.") || k.starts_with("k3s.") {
        ("K8S", "☸", "#0284c7", "#ffffff")
    } else if k.starts_with("writer")
        || k.starts_with("replica")
        || k.starts_with("replication")
        || k.starts_with("slot.")
        || k.starts_with("archiver.")
        || k.starts_with("walspool.")
    {
        ("DB", "◈", "#4f46e5", "#ffffff")
    } else if k.starts_with("disk") {
        ("DISK", "▣", "#0d9488", "#ffffff")
    } else if k.starts_with("backup") || k.starts_with("host-backup") {
        ("BAK", "⛁", "#059669", "#ffffff")
    } else if k.starts_with("api.") {
        ("API", "⚡", "#7c3aed", "#ffffff")
    } else if k.starts_with("cdn.") {
        ("CDN", "◎", "#0891b2", "#ffffff")
    } else if k.starts_with("peer.") || k.starts_with("forward.") {
        ("NET", "⇄", "#2563eb", "#ffffff")
    } else if k.starts_with("container.") {
        ("DOCKER", "⬡", "#0369a1", "#ffffff")
    } else if k.starts_with("temp.") {
        ("TEMP", "▲", "#ea580c", "#ffffff")
    } else if k.starts_with("log.") {
        ("LOG", "≡", "#be185d", "#ffffff")
    } else if k.starts_with("unit.")
        || k.starts_with("expected.")
        || k.starts_with("restarts.")
        || k.starts_with("timer.")
    {
        ("SVC", "⚙", "#475569", "#ffffff")
    } else {
        ("OPS", "★", "#334155", "#ffffff")
    }
}

/// Split an optional trailing diagnostic command (`next: ...` or `(systemctl/journalctl/docker ...)`)
/// so the HTML card can show it in a dedicated copyable monospace box.
pub fn split_detail_command(detail: &str) -> (&str, Option<&str>) {
    if let Some((head, cmd)) = detail.split_once(". next: ") {
        return (head.trim(), Some(cmd.trim()));
    }
    if let Some((head, cmd)) = detail.split_once(" next: ") {
        return (head.trim(), Some(cmd.trim()));
    }
    if let Some((head, cmd)) = detail.split_once("; see ") {
        return (head.trim(), Some(cmd.trim()));
    }
    if let Some(trimmed) = detail.strip_suffix(')') {
        for needle in [" (systemctl ", " (journalctl ", " (docker "] {
            if let Some(at) = trimmed.rfind(needle) {
                let head = trimmed[..at].trim();
                let cmd = trimmed[at + 2..].trim();
                if !head.is_empty() && !cmd.is_empty() {
                    return (head, Some(cmd));
                }
            }
        }
    }
    (detail.trim(), None)
}

fn format_duration(mins: i64) -> String {
    if mins < 60 {
        format!("{mins}m")
    } else if mins < 24 * 60 {
        let h = mins / 60;
        let m = mins % 60;
        if m == 0 {
            format!("{h}h")
        } else {
            format!("{h}h {m}m")
        }
    } else {
        let d = mins / (24 * 60);
        let h = (mins % (24 * 60)) / 60;
        format!("{d}d {h}h")
    }
}

fn format_utc(ts: i64) -> String {
    chrono::DateTime::from_timestamp(ts, 0)
        .map(|t| t.format("%Y-%m-%d %H:%M UTC").to_string())
        .unwrap_or_default()
}

fn dot_badge(dot_color: &str, text: &str, bg: &str, fg: &str, border: &str) -> String {
    format!(
        r#"<span style="display:inline-block;padding:2px 9px;border-radius:999px;font-size:11px;font-weight:700;letter-spacing:0.3px;background:{bg};color:{fg};border:1px solid {border};line-height:18px;vertical-align:middle;margin-right:6px;margin-bottom:4px;"><span style="display:inline-block;width:7px;height:7px;border-radius:999px;background:{dot_color};vertical-align:middle;margin-right:5px;"></span>{}</span>"#,
        escape_html(text)
    )
}

fn solid_badge(symbol: &str, text: &str, bg: &str, fg: &str, border: &str) -> String {
    format!(
        r#"<span style="display:inline-block;padding:2px 9px;border-radius:999px;font-size:11px;font-weight:700;letter-spacing:0.3px;background:{bg};color:{fg};border:1px solid {border};line-height:18px;vertical-align:middle;margin-right:6px;margin-bottom:4px;">{symbol}&nbsp;{}</span>"#,
        escape_html(text)
    )
}

fn sev_palette(
    sev: Sev,
) -> (
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    &'static str,
) {
    // (accent, card_bg, pill_bg, pill_fg, pill_border, dot_color)
    match sev {
        Sev::Crit => (
            "#ef4444", "#fef2f2", "#fee2e2", "#991b1b", "#fca5a5", "#ef4444",
        ),
        Sev::Warn => (
            "#f59e0b", "#fffbeb", "#fef3c7", "#92400e", "#fcd34d", "#f59e0b",
        ),
        Sev::Ok => (
            "#10b981", "#ecfdf5", "#d1fae5", "#065f46", "#6ee7b7", "#10b981",
        ),
    }
}

fn render_event_card(
    key: &str,
    sev: Sev,
    action_pill: Option<(&str, &str, &str, &str, &str)>,
    duration: Option<String>,
    detail: &str,
) -> String {
    let (accent, card_bg, pill_bg, pill_fg, pill_border, dot) = sev_palette(sev);
    let (cat_tag, cat_glyph, cat_bg, cat_fg) = category_badge(key);
    let sev_text = match sev {
        Sev::Crit => "CRIT",
        Sev::Warn => "WARN",
        Sev::Ok => "OK",
    };
    let mut pills = String::new();
    if let Some((sym, label, bg, fg, bdr)) = action_pill {
        pills.push_str(&solid_badge(sym, label, bg, fg, bdr));
    }
    pills.push_str(&dot_badge(dot, sev_text, pill_bg, pill_fg, pill_border));
    if let Some(dur) = duration {
        pills.push_str(&solid_badge("◷", &dur, "#f1f5f9", "#475569", "#cbd5e1"));
    }

    let cat_chip = format!(
        r#"<span style="display:inline-block;padding:2px 7px;border-radius:6px;background:{cat_bg};color:{cat_fg};font-family:-apple-system,BlinkMacSystemFont,'Segoe UI',Roboto,sans-serif;font-size:10px;font-weight:800;letter-spacing:0.4px;vertical-align:middle;margin-right:7px;">{cat_glyph}&nbsp;{cat_tag}</span>"#
    );

    let (body_text, cmd_opt) = split_detail_command(detail);
    let cmd_block = match cmd_opt {
        Some(cmd) => format!(
            r#"<div style="margin-top:10px;padding:9px 12px;border-radius:8px;background:#0f172a;color:#e2e8f0;font-family:ui-monospace,SFMono-Regular,Menlo,Consolas,monospace;font-size:12px;line-height:1.45;word-break:break-all;"><span style="color:#ffd33d;font-weight:700;margin-right:6px;">▶</span>{}</div>"#,
            escape_html(cmd)
        ),
        None => String::new(),
    };

    format!(
        r#"<div style="margin:0 0 12px 0;padding:14px 16px;border-radius:10px;background:{card_bg};border:1px solid #e2e8f0;border-left:4px solid {accent};">
  <div style="margin:0 0 8px 0;">{pills}</div>
  <div style="font-family:ui-monospace,SFMono-Regular,Menlo,Consolas,monospace;font-size:13.5px;font-weight:700;color:#0f172a;margin:0 0 6px 0;word-break:break-word;line-height:1.4;">{cat_chip}{}</div>
  <div style="font-size:13px;line-height:1.5;color:#334155;margin:0;word-break:break-word;">{}</div>
  {cmd_block}
</div>"#,
        escape_html(key),
        escape_html(body_text)
    )
}

#[allow(clippy::too_many_arguments)]
fn wrap_shell(
    top_accent: &str,
    icon_bg: &str,
    icon_glyph: &str,
    headline: &str,
    subtitle: &str,
    host: &str,
    timestamp: &str,
    summary_pills: &str,
    body_html: &str,
) -> String {
    let host_tag = if host.contains("pi") { "PI" } else { "HOST" };
    let ver = env!("CARGO_PKG_VERSION");
    format!(
        r#"<!doctype html>
<html lang="en">
<head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"></head>
<body style="margin:0;padding:16px 10px;background:#eef2f7;font-family:-apple-system,BlinkMacSystemFont,'Segoe UI',Roboto,Helvetica,Arial,sans-serif;color:#0f172a;">
  <table role="presentation" cellpadding="0" cellspacing="0" width="100%" style="max-width:680px;margin:0 auto;border-collapse:separate;border-spacing:0;background:#ffffff;border-radius:14px;overflow:hidden;border:1px solid #cbd5e1;box-shadow:0 4px 18px rgba(15,23,42,0.08);">
    <tr>
      <td style="height:5px;background:{top_accent};font-size:0;line-height:0;">&nbsp;</td>
    </tr>
    <tr>
      <td style="background:#111521;padding:20px 24px;color:#f8fafc;">
        <div style="margin:0 0 12px 0;">
          <span style="display:inline-block;padding:3px 10px;border-radius:999px;background:#ffd33d;color:#111521;font-size:11px;font-weight:800;letter-spacing:0.4px;text-transform:uppercase;margin-right:8px;">⚡ Pokoin Alerts</span>
          <span style="display:inline-block;padding:3px 10px;border-radius:999px;background:#1e293b;color:#e2e8f0;font-size:11px;font-weight:700;border:1px solid #334155;"><span style="color:#ffd33d;margin-right:4px;">{host_tag}</span>{}</span>
        </div>
        <table role="presentation" cellpadding="0" cellspacing="0" style="border-collapse:collapse;margin:0 0 10px 0;">
          <tr>
            <td style="vertical-align:middle;padding-right:12px;">
              <div style="width:36px;height:36px;line-height:36px;text-align:center;border-radius:10px;background:{icon_bg};color:#ffffff;font-size:18px;font-weight:800;">{icon_glyph}</div>
            </td>
            <td style="vertical-align:middle;">
              <div style="font-size:20px;font-weight:800;line-height:1.2;color:#ffffff;margin:0 0 3px 0;">{}</div>
              <div style="font-size:12.5px;color:#94a3b8;margin:0;">{} &nbsp;·&nbsp; ◷ {}</div>
            </td>
          </tr>
        </table>
        <div style="margin-top:6px;">{summary_pills}</div>
      </td>
    </tr>
    <tr>
      <td style="padding:20px 24px 8px 24px;background:#ffffff;">
        {body_html}
      </td>
    </tr>
    <tr>
      <td style="padding:14px 24px;background:#f8fafc;border-top:1px solid #e2e8f0;font-size:12px;color:#64748b;">
        <span style="display:inline-block;width:7px;height:7px;border-radius:999px;background:{top_accent};vertical-align:middle;margin-right:6px;"></span>host <strong style="color:#334155;">{}</strong> &nbsp;·&nbsp; sentinel <strong style="color:#334155;">{ver}</strong> &nbsp;·&nbsp; Pokoin Infrastructure
      </td>
    </tr>
  </table>
</body>
</html>"#,
        escape_html(host),
        escape_html(headline),
        escape_html(subtitle),
        escape_html(timestamp),
        escape_html(host),
    )
}

pub fn sentinel_subject_icon(
    events: &[Event],
    active: &BTreeMap<String, AlertState>,
) -> &'static str {
    let firing_crit = events
        .iter()
        .any(|e| e.kind != EventKind::Resolved && e.sev == Sev::Crit);
    let firing_warn = events
        .iter()
        .any(|e| e.kind != EventKind::Resolved && e.sev == Sev::Warn);
    let active_crit = active.values().any(|s| s.alerted && s.sev == Sev::Crit);
    if firing_crit {
        "🔴"
    } else if firing_warn {
        "🟠"
    } else if active_crit {
        "🟡"
    } else {
        "✅"
    }
}

pub fn render_sentinel_html(
    events: &[Event],
    active: &BTreeMap<String, AlertState>,
    summary: Option<SummaryCounts>,
    host: &str,
    now: i64,
) -> String {
    let firing_crit = events
        .iter()
        .filter(|e| e.kind != EventKind::Resolved && e.sev == Sev::Crit)
        .count();
    let firing_warn = events
        .iter()
        .filter(|e| e.kind != EventKind::Resolved && e.sev == Sev::Warn)
        .count();
    let resolved = events
        .iter()
        .filter(|e| e.kind == EventKind::Resolved)
        .count();

    let others: Vec<_> = active
        .iter()
        .filter(|(k, s)| s.alerted && !events.iter().any(|e| &e.key == *k))
        .collect();
    let active_crit_total = active
        .values()
        .filter(|s| s.alerted && s.sev == Sev::Crit)
        .count();

    let (top_accent, icon_bg, icon_glyph, headline) = if firing_crit > 0 {
        (
            "#ef4444",
            "#dc2626",
            "!",
            format!(
                "{firing_crit} Critical Alert{}",
                if firing_crit == 1 { "" } else { "s" }
            ),
        )
    } else if firing_warn > 0 {
        (
            "#f59e0b",
            "#d97706",
            "▲",
            format!(
                "{firing_warn} Warning{}",
                if firing_warn == 1 { "" } else { "s" }
            ),
        )
    } else if active_crit_total > 0 {
        (
            "#f59e0b",
            "#059669",
            "✓",
            format!("{resolved} Resolved · {active_crit_total} Still Active"),
        )
    } else {
        (
            "#10b981",
            "#059669",
            "✓",
            format!(
                "{resolved} Alert{} Resolved — All Clear",
                if resolved == 1 { "" } else { "s" }
            ),
        )
    };

    let subtitle = match (firing_crit + firing_warn, resolved) {
        (f, 0) => format!("{f} firing event{}", if f == 1 { "" } else { "s" }),
        (0, r) => format!("{r} check{} recovered", if r == 1 { "" } else { "s" }),
        (f, r) => format!("{f} firing · {r} recovered"),
    };

    let mut summary_pills = String::new();
    if let Some(s) = summary {
        if s.crit > 0 {
            summary_pills.push_str(&dot_badge(
                "#ef4444",
                &format!("{} CRIT", s.crit),
                "#450a0a",
                "#fecaca",
                "#b91c1c",
            ));
        }
        if s.warn > 0 {
            summary_pills.push_str(&dot_badge(
                "#f59e0b",
                &format!("{} WARN", s.warn),
                "#451a03",
                "#fde68a",
                "#b45309",
            ));
        }
        summary_pills.push_str(&dot_badge(
            "#10b981",
            &format!("{} OK", s.ok),
            "#022c22",
            "#a7f3d0",
            "#047857",
        ));
    } else {
        if firing_crit > 0 {
            summary_pills.push_str(&dot_badge(
                "#ef4444",
                &format!("{firing_crit} CRIT"),
                "#450a0a",
                "#fecaca",
                "#b91c1c",
            ));
        }
        if firing_warn > 0 {
            summary_pills.push_str(&dot_badge(
                "#f59e0b",
                &format!("{firing_warn} WARN"),
                "#451a03",
                "#fde68a",
                "#b45309",
            ));
        }
        if resolved > 0 {
            summary_pills.push_str(&dot_badge(
                "#10b981",
                &format!("{resolved} RESOLVED"),
                "#022c22",
                "#a7f3d0",
                "#047857",
            ));
        }
    }

    let mut body = String::new();
    body.push_str(r#"<div style="font-size:11.5px;font-weight:800;text-transform:uppercase;letter-spacing:0.7px;color:#475569;margin:0 0 10px 0;">⚡ Changed Now</div>"#);
    for e in events {
        let action = match (e.kind, e.sev) {
            (EventKind::Firing, Sev::Warn) => ("▲", "NEW", "#d97706", "#ffffff", "#b45309"),
            (EventKind::Firing, _) => ("!", "NEW", "#dc2626", "#ffffff", "#b91c1c"),
            (EventKind::Escalated, _) => ("↑", "ESCALATED", "#991b1b", "#ffffff", "#7f1d1d"),
            (EventKind::Reminder, Sev::Warn) => ("●", "REMINDER", "#d97706", "#ffffff", "#b45309"),
            (EventKind::Reminder, _) => ("●", "STILL FIRING", "#dc2626", "#ffffff", "#b91c1c"),
            (EventKind::Resolved, _) => ("✓", "RESOLVED", "#059669", "#ffffff", "#047857"),
        };
        let mins = (now - e.since).max(0) / 60;
        body.push_str(&render_event_card(
            &e.key,
            e.sev,
            Some(action),
            Some(format_duration(mins)),
            &e.detail,
        ));
    }

    if !others.is_empty() {
        body.push_str(&format!(
            r#"<div style="font-size:11.5px;font-weight:800;text-transform:uppercase;letter-spacing:0.7px;color:#475569;margin:18px 0 10px 0;">● Also Still Active ({})</div>"#,
            others.len()
        ));
        for (k, s) in others {
            let mins = (now - s.since).max(0) / 60;
            body.push_str(&render_event_card(
                k,
                s.sev,
                None,
                Some(format_duration(mins)),
                &s.detail,
            ));
        }
    }

    wrap_shell(
        top_accent,
        icon_bg,
        icon_glyph,
        &headline,
        &subtitle,
        host,
        &format_utc(now),
        &summary_pills,
        &body,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn render_unit_failure_html(
    unit: &str,
    result: &str,
    folded: u32,
    cooldown_h: i64,
    status_block: &str,
    journal: &str,
    host: &str,
    now: i64,
) -> String {
    let pills = format!(
        "{}{}",
        dot_badge("#ef4444", "UNIT FAILED", "#450a0a", "#fecaca", "#b91c1c"),
        solid_badge("⚙", result, "#1e293b", "#e2e8f0", "#475569"),
    );
    let mut body = String::new();
    if folded > 0 {
        body.push_str(&format!(
            r#"<div style="margin:0 0 12px 0;padding:10px 14px;border-radius:8px;background:#fffbeb;border:1px solid #fcd34d;color:#92400e;font-size:13px;"><strong>{folded}</strong> earlier failure(s) of this unit in the last {cooldown_h} h were folded.</div>"#
        ));
    }
    body.push_str(&format!(
        r#"<div style="font-size:11.5px;font-weight:800;text-transform:uppercase;letter-spacing:0.7px;color:#475569;margin:0 0 8px 0;">⚙ Unit Status</div>
<pre style="margin:0 0 16px 0;padding:12px 14px;border-radius:8px;background:#f8fafc;border:1px solid #e2e8f0;font-family:ui-monospace,SFMono-Regular,Menlo,Consolas,monospace;font-size:12px;line-height:1.45;color:#1e293b;white-space:pre-wrap;word-break:break-word;">{}</pre>
<div style="font-size:11.5px;font-weight:800;text-transform:uppercase;letter-spacing:0.7px;color:#475569;margin:0 0 8px 0;">≡ Recent Journal</div>
<pre style="margin:0 0 12px 0;padding:12px 14px;border-radius:8px;background:#0f172a;color:#e2e8f0;font-family:ui-monospace,SFMono-Regular,Menlo,Consolas,monospace;font-size:11.5px;line-height:1.45;white-space:pre-wrap;word-break:break-word;">{}</pre>"#,
        escape_html(status_block.trim()),
        escape_html(journal.trim()),
    ));
    wrap_shell(
        "#ef4444",
        "#dc2626",
        "!",
        &format!("{unit} failed"),
        &format!("systemd exit result: {result}"),
        host,
        &format_utc(now),
        &pills,
        &body,
    )
}

pub fn render_plain_card_html(subject: &str, text: &str, host: &str, now: i64) -> String {
    let lower = subject.to_ascii_lowercase();
    let (accent, icon_bg, icon_glyph, pill) = if lower.contains("fail")
        || lower.contains("crit")
        || lower.contains("offline")
        || lower.contains("down")
    {
        (
            "#ef4444",
            "#dc2626",
            "!",
            dot_badge("#ef4444", "ALERT", "#450a0a", "#fecaca", "#b91c1c"),
        )
    } else if lower.contains("warn") || lower.contains("weekly") {
        (
            "#f59e0b",
            "#d97706",
            "▲",
            dot_badge("#f59e0b", "SUMMARY", "#451a03", "#fde68a", "#b45309"),
        )
    } else if lower.contains("resolved")
        || lower.contains("passed")
        || lower.contains("back")
        || lower.contains("ok")
    {
        (
            "#10b981",
            "#059669",
            "✓",
            dot_badge("#10b981", "HEALTHY", "#022c22", "#a7f3d0", "#047857"),
        )
    } else {
        (
            "#3b82f6",
            "#2563eb",
            "i",
            dot_badge("#3b82f6", "NOTICE", "#172554", "#bfdbfe", "#1d4ed8"),
        )
    };
    let body = format!(
        r#"<pre style="margin:0 0 12px 0;padding:14px 16px;border-radius:10px;background:#f8fafc;border:1px solid #e2e8f0;border-left:4px solid {accent};font-family:ui-monospace,SFMono-Regular,Menlo,Consolas,monospace;font-size:12.5px;line-height:1.55;color:#1e293b;white-space:pre-wrap;word-break:break-word;">{}</pre>"#,
        escape_html(text.trim())
    );
    wrap_shell(
        accent,
        icon_bg,
        icon_glyph,
        subject,
        "Pokoin operational notice",
        host,
        &format_utc(now),
        &pill,
        &body,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_next_command_and_escapes_html() {
        let (msg, cmd) = split_detail_command(
            "cloudflared: 12 restarts <ok>. next: docker exec pokoin-k3s kubectl -n pokoin-overflow describe pod a",
        );
        assert_eq!(msg, "cloudflared: 12 restarts <ok>");
        assert_eq!(
            cmd,
            Some("docker exec pokoin-k3s kubectl -n pokoin-overflow describe pod a")
        );
        assert_eq!(escape_html("<a&b>"), "&lt;a&amp;b&gt;");
    }

    #[test]
    fn renders_sentinel_html_with_icons_badges_and_command_box() {
        let events = vec![Event {
            kind: EventKind::Resolved,
            key: "pods.restarted.pokoin-api".into(),
            sev: Sev::Ok,
            detail: "pokoin-api: no container restart in the last hour".into(),
            since: 1_797_400_000,
        }];
        let mut active = BTreeMap::new();
        active.insert(
            "pods.restarted.cloudflared".into(),
            AlertState {
                sev: Sev::Crit,
                streak: 5,
                alerted: true,
                since: 1_797_398_000,
                last_mail: 1_797_398_000,
                detail: "cloudflared: 12 restarts. next: docker exec pokoin-k3s kubectl get pods"
                    .into(),
            },
        );
        let html = render_sentinel_html(
            &events,
            &active,
            Some(SummaryCounts {
                ok: 72,
                warn: 1,
                crit: 2,
            }),
            "nespc",
            1_797_402_340,
        );
        assert!(html.contains("Pokoin Alerts"));
        assert!(html.contains("RESOLVED"));
        assert!(html.contains("Also Still Active (1)"));
        assert!(html.contains("docker exec pokoin-k3s kubectl get pods"));
        assert!(html.contains("K8S"));
        assert!(html.contains("72 OK"));
        let crit_events = vec![
            Event {
                kind: EventKind::Firing,
                key: "api.ready".into(),
                sev: Sev::Crit,
                detail: "pokoin-rust-api not ready (ok=false, ready=false, db=false, redis=true). next: journalctl -u pokoin-rust-api -n 40".into(),
                since: 1_797_402_000,
            },
            Event {
                kind: EventKind::Firing,
                key: "writer.connections".into(),
                sev: Sev::Warn,
                detail: "105 client connections on the writer (warn 100, crit 120, max_connections 200)".into(),
                since: 1_797_401_700,
            },
            Event {
                kind: EventKind::Resolved,
                key: "cdn.local".into(),
                sev: Sev::Ok,
                detail: "nespc-leftover healthy (80258 indexed)".into(),
                since: 1_797_400_500,
            },
        ];
        let html2 = render_sentinel_html(
            &crit_events,
            &BTreeMap::new(),
            Some(SummaryCounts {
                ok: 75,
                warn: 1,
                crit: 1,
            }),
            "pi-home",
            1_797_402_340,
        );
        assert!(html2.contains("1 Critical Alert"));
        assert!(html2.contains("API"));
        assert!(html2.contains("CDN"));
        assert!(html2.contains("journalctl -u pokoin-rust-api -n 40"));
    }
}
