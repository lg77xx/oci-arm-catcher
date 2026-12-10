//! Best-effort push notification when the hunt ends, for when nobody is watching the terminal.
//!
//! A Feishu/Lark custom bot (`.../open-apis/bot/v2/hook/...`) gets its own body shape; anything
//! else gets a plain `{"title","text"}` POST, which ntfy, Bark, Slack, DingTalk and a self-hosted
//! endpoint all accept or ignore.

use std::time::Duration;

use crate::settings::EnvFile;

/// Where the URL comes from: the environment first, then `.env`.
const KEYS: [&str; 2] = ["NOTIFY_URL", "NOTIFY_WEBHOOK"];

/// A webhook to POST to. Constructed once; sending is best-effort.
pub struct Notifier {
    url: String,
    feishu: bool,
}

impl Notifier {
    /// `None` when no URL is configured, or it is not an `http(s)` URL.
    pub fn from_env(file: &EnvFile) -> Option<Self> {
        let url = KEYS
            .iter()
            .find_map(|key| std::env::var(key).ok().or_else(|| file.get(*key).cloned()))?
            .trim()
            .to_owned();
        if !url.starts_with("https://") && !url.starts_with("http://") {
            return None;
        }
        let feishu = url.contains("/open-apis/bot/v2/hook/") || url.contains("open.feishu.cn");
        Some(Self { url, feishu })
    }

    /// POST the message. Errors are redacted: the URL carries the bot secret.
    pub fn send(&self, title: &str, text: &str) -> Result<(), String> {
        let body = if self.feishu {
            serde_json::json!({
                "msg_type": "text",
                "content": { "text": format!("{title}\n{text}") },
            })
        } else {
            serde_json::json!({ "title": title, "text": text })
        };
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(10)))
            .http_status_as_error(false)
            .build()
            .into();
        let mut response = agent
            .post(&self.url)
            .send_json(&body)
            .map_err(|e| self.redact(&e.to_string()))?;
        let status = response.status().as_u16();
        let text = response.body_mut().read_to_string().unwrap_or_default();
        if !(200..300).contains(&status) {
            return Err(self.redact(&format!("HTTP {status}: {text}")));
        }
        // Feishu answers 200 for a rejected bot too; the code carries the verdict.
        if self.feishu
            && let Ok(json) = serde_json::from_str::<serde_json::Value>(&text)
            && json
                .get("code")
                .and_then(|c| c.as_i64())
                .is_some_and(|c| c != 0)
        {
            return Err(self.redact(&format!("Feishu rejected it: {text}")));
        }
        Ok(())
    }

    fn redact(&self, message: &str) -> String {
        message.replace(&self.url, "<NOTIFY_URL>")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn notifier(url: &str) -> Notifier {
        Notifier::from_env(&EnvFile::from([("NOTIFY_URL".to_owned(), url.to_owned())]))
            .expect("a valid http(s) URL")
    }

    #[test]
    fn feishu_hooks_get_the_feishu_body_shape() {
        let n = notifier("https://open.feishu.cn/open-apis/bot/v2/hook/abc");
        assert!(n.feishu);
    }

    #[test]
    fn other_endpoints_get_the_generic_shape() {
        assert!(!notifier("https://ntfy.sh/my-topic").feishu);
        assert!(!notifier("https://api.day.app/key").feishu);
    }

    #[test]
    fn non_http_urls_are_ignored_rather_than_breaking_the_hunt() {
        assert!(
            Notifier::from_env(&EnvFile::from([(
                "NOTIFY_URL".to_owned(),
                "not-a-url".to_owned()
            )]))
            .is_none()
        );
    }

    #[test]
    fn errors_never_print_the_bot_secret() {
        let n = notifier("https://open.feishu.cn/open-apis/bot/v2/hook/secret-token");
        assert_eq!(
            n.redact("failed: https://open.feishu.cn/open-apis/bot/v2/hook/secret-token"),
            "failed: <NOTIFY_URL>"
        );
    }
}
