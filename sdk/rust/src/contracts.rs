//! Serde types and constants for Kumikit's built-in plugin contracts (ADR 0052).
//!
//! These match the JSON schemas in `contracts/` (`kumikit.usage@1`,
//! `kumikit.agent-commands@1`).

/// The `kumikit.usage@1` contract: account plan limits reported by providers and
/// refreshed on demand.
pub mod usage {
    use serde::{Deserialize, Serialize};

    /// Contract identifier.
    pub const CONTRACT: &str = "kumikit.usage@1";
    /// Core-scoped retained topic carrying plan-limit snapshots.
    pub const LIMITS_TOPIC: &str = "contract:kumikit.usage@1/limits";
    /// Contract method implemented by providers that can read limits on demand.
    pub const METHOD_READ_LIMITS: &str = "read-limits";
    /// Contract method implemented by the limits coordinator for coalesced refreshes.
    pub const METHOD_REFRESH: &str = "refresh";
    /// Maximum number of windows kept in one [`Limits`] snapshot.
    pub const MAX_WINDOWS: usize = 32;
    /// Maximum byte length of text fields in [`Limits`] and [`LimitWindow`].
    pub const MAX_TEXT: usize = 200;

    /// One rolling or quota window inside a provider's plan limits.
    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    #[serde(rename_all = "camelCase")]
    pub struct LimitWindow {
        /// Stable window identifier within this provider.
        pub id: String,
        /// Short label shown in the usage meter (e.g. `"5 hours"`).
        pub label: String,
        /// Optional group heading when a provider reports several window groups.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub group: Option<String>,
        /// Percentage of the window used, clamped to `0.0..=100.0`.
        pub used_percent: f64,
        /// Optional RFC 3339 UTC timestamp when the window resets.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub resets_at: Option<String>,
        /// Optional model id when this window applies to a single model.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub model: Option<String>,
    }

    /// A provider's account plan limits snapshot.
    #[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
    #[serde(rename_all = "camelCase")]
    pub struct Limits {
        /// Optional plan display name (e.g. `"Pro"`, `"Max"`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub plan: Option<String>,
        /// Optional account identifier or email.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub account: Option<String>,
        /// Optional `https://` URL for managing the account/plan.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub account_url: Option<String>,
        /// Quota windows in display order.
        #[serde(default)]
        pub windows: Vec<LimitWindow>,
    }

    /// Message payload on `contract:kumikit.usage@1/limits` and result of `refresh`.
    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    #[serde(rename_all = "camelCase")]
    pub struct Snapshot {
        /// Qualified provider id (`<plugin>/<local>`).
        pub provider: String,
        /// Latest limits snapshot, or `None` if the provider reports none.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub limits: Option<Limits>,
        /// Optional RFC 3339 UTC timestamp when this snapshot was observed.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub observed: Option<String>,
    }

    /// Parameters for `kumikit.usage@1/refresh`.
    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(rename_all = "camelCase")]
    pub struct RefreshParams {
        /// Qualified provider id to refresh.
        pub provider: String,
    }

    fn cut(s: String) -> String {
        if s.len() <= MAX_TEXT {
            return s;
        }
        let mut end = MAX_TEXT;
        while !s.is_char_boundary(end) {
            end -= 1;
        }
        s[..end].to_owned()
    }

    /// Checks and tidies a [`Limits`] snapshot: rejects non-finite percentages, >32 windows,
    /// or malformed reset timestamps; clamps percentages to `0.0..=100.0`; trims text fields
    /// to 200 bytes; keeps `account_url` only when it is a valid `https://` URI.
    pub fn sanitize_limits(mut limits: Limits) -> Result<Limits, String> {
        if limits.windows.len() > MAX_WINDOWS {
            return Err(format!("at most {MAX_WINDOWS} limit windows"));
        }
        for w in &mut limits.windows {
            if !w.used_percent.is_finite() {
                return Err(format!("window {} has no valid percentage", w.id));
            }
            w.used_percent = w.used_percent.clamp(0.0, 100.0);
            w.id = cut(std::mem::take(&mut w.id));
            w.label = cut(std::mem::take(&mut w.label));
            w.group = w.group.take().map(cut);
            w.model = w.model.take().map(cut);
            if let Some(at) = &w.resets_at
                && !looks_like_rfc3339(at)
            {
                return Err(format!(
                    "window {} has a reset time that is not RFC 3339: {at}",
                    w.id
                ));
            }
        }
        limits.plan = limits.plan.take().map(cut);
        limits.account = limits.account.take().map(cut);
        limits.account_url = limits.account_url.take().filter(|u| {
            u.starts_with("https://") && u.len() <= 2048 && !u.contains(char::is_whitespace)
        });
        Ok(limits)
    }

    /// Lightweight RFC 3339 timestamp sanity check (avoids pulling a datetime crate into WASM).
    fn looks_like_rfc3339(s: &str) -> bool {
        let bytes = s.as_bytes();
        // Minimum: YYYY-MM-DDTHH:MM:SSZ (20 bytes)
        if bytes.len() < 20 {
            return false;
        }
        let digit = |i: usize| bytes[i].is_ascii_digit();
        if !(digit(0)
            && digit(1)
            && digit(2)
            && digit(3)
            && bytes[4] == b'-'
            && digit(5)
            && digit(6)
            && bytes[7] == b'-'
            && digit(8)
            && digit(9)
            && matches!(bytes[10], b'T' | b't' | b' ')
            && digit(11)
            && digit(12)
            && bytes[13] == b':'
            && digit(14)
            && digit(15)
            && bytes[16] == b':'
            && digit(17)
            && digit(18))
        {
            return false;
        }
        let mut i = 19;
        if i < bytes.len() && bytes[i] == b'.' {
            i += 1;
            let start = i;
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
            }
            if i == start {
                return false;
            }
        }
        let tz = &bytes[i..];
        if tz == b"Z" || tz == b"z" {
            return true;
        }
        tz.len() == 6
            && matches!(tz[0], b'+' | b'-')
            && tz[1].is_ascii_digit()
            && tz[2].is_ascii_digit()
            && tz[3] == b':'
            && tz[4].is_ascii_digit()
            && tz[5].is_ascii_digit()
    }
}

/// The `kumikit.agent-commands@1` contract: slash commands offered by a thread's agent.
pub mod agent_commands {
    use serde::{Deserialize, Serialize};

    /// Contract identifier.
    pub const CONTRACT: &str = "kumikit.agent-commands@1";
    /// Workspace-scoped retained topic carrying slash commands per thread.
    pub const COMMANDS_TOPIC: &str = "contract:kumikit.agent-commands@1/commands";

    /// One slash command an agent offers in the composer.
    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(rename_all = "camelCase")]
    pub struct CommandInfo {
        /// Command name without leading `/`.
        pub name: String,
        /// Optional short description shown in the picker.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub description: Option<String>,
        /// Optional argument hint (e.g. `"<file>"`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub hint: Option<String>,
    }

    /// Message payload on `contract:kumikit.agent-commands@1/commands`, retained under
    /// the thread id.
    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(rename_all = "camelCase")]
    pub struct CommandsMessage {
        /// Thread id these slash commands belong to.
        pub thread: String,
        /// Available slash commands.
        pub commands: Vec<CommandInfo>,
    }
}

#[cfg(test)]
mod tests {
    use super::usage::*;

    fn win(pct: f64) -> LimitWindow {
        LimitWindow {
            id: "w".into(),
            label: "5 hours".into(),
            group: None,
            used_percent: pct,
            resets_at: Some("2026-11-15T15:00:00.000Z".into()),
            model: None,
        }
    }

    #[test]
    fn sanitize_tidies_and_rejects_bad_limits() {
        let ok = sanitize_limits(Limits {
            plan: Some("x".repeat(400)),
            account: None,
            account_url: Some("http://insecure.example".into()),
            windows: vec![win(150.0), win(-5.0)],
        })
        .unwrap();
        assert_eq!(ok.plan.unwrap().len(), MAX_TEXT);
        assert_eq!(ok.account_url, None);
        assert_eq!(ok.windows[0].used_percent, 100.0);
        assert_eq!(ok.windows[1].used_percent, 0.0);

        let nan = Limits {
            windows: vec![win(f64::NAN)],
            ..Default::default()
        };
        assert!(sanitize_limits(nan).is_err());

        let mut bad_ts = win(10.0);
        bad_ts.resets_at = Some("tomorrow".into());
        assert!(
            sanitize_limits(Limits {
                windows: vec![bad_ts],
                ..Default::default()
            })
            .is_err()
        );
    }
}
