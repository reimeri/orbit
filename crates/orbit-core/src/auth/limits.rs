//! Account-wide ChatGPT limits, independent of per-session token accounting.
use super::Auth;
use anyhow::{Result, ensure};
use serde::Deserialize;
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Window {
    pub remaining: u8,
    pub resets_at: Option<u64>,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct AccountLimits {
    pub plan_type: Option<String>,
    pub five_hour: Option<Window>,
    pub weekly: Option<Window>,
}

impl AccountLimits {
    pub fn has_windows(&self) -> bool {
        self.five_hour.is_some() || self.weekly.is_some()
    }
}

#[derive(Deserialize)]
struct Usage {
    plan_type: Option<String>,
    rate_limit: Option<Windows>,
}
#[derive(Deserialize)]
struct Windows {
    primary_window: Option<WireWindow>,
    secondary_window: Option<WireWindow>,
}
#[derive(Deserialize)]
struct WireWindow {
    used_percent: u8,
    limit_window_seconds: u64,
    reset_at: Option<u64>,
}

impl Usage {
    fn limits(self) -> Result<AccountLimits> {
        let mut limits = AccountLimits {
            plan_type: self.plan_type,
            ..AccountLimits::default()
        };
        if let Some(windows) = self.rate_limit {
            for window in [windows.primary_window, windows.secondary_window]
                .into_iter()
                .flatten()
            {
                let slot = match window.limit_window_seconds {
                    18_000 => &mut limits.five_hour,
                    604_800 => &mut limits.weekly,
                    _ => continue,
                };
                ensure!(window.used_percent <= 100, "Invalid used percentage");
                *slot = Some(Window {
                    remaining: 100 - window.used_percent,
                    resets_at: window.reset_at,
                });
            }
        }
        Ok(limits)
    }
}

impl Auth {
    pub async fn account_limits(self: &Arc<Self>) -> Result<AccountLimits> {
        self.fetch_limits("https://chatgpt.com/backend-api/wham/usage")
            .await
    }

    async fn fetch_limits(self: &Arc<Self>, endpoint: &str) -> Result<AccountLimits> {
        let mut credentials = self.token(None).await?;
        let mut refreshed = false;
        loop {
            let mut request = self
                .client
                .get(endpoint)
                .header("originator", "orbit")
                .header(
                    reqwest::header::USER_AGENT,
                    concat!("orbit/", env!("CARGO_PKG_VERSION")),
                )
                .bearer_auth(&credentials.access_token);
            if let Some(id) = &credentials.account_id {
                request = request.header("ChatGPT-Account-Id", id);
            }
            let response = request.send().await?;
            if response.status() == reqwest::StatusCode::UNAUTHORIZED && !refreshed {
                credentials = self.token(Some(&credentials.access_token)).await?;
                refreshed = true;
                continue;
            }
            return response.error_for_status()?.json::<Usage>().await?.limits();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        auth::Credentials,
        store::{Store, now},
        test_support::server,
    };

    #[tokio::test]
    async fn account_usage_refreshes_rejected_login_and_maps_windows_by_duration() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(temp.path().into()).unwrap();
        store
            .write(
                "auth.json",
                &Credentials {
                    access_token: "old".into(),
                    refresh_token: "refresh".into(),
                    account_id: Some("workspace".into()),
                    email: None,
                    expires_at: now() + 3600,
                },
            )
            .unwrap();
        let (url, mut received, task) = server([
            (401, "{}".into()),
            (200, r#"{"access_token":"new","expires_in":3600}"#.into()),
            (200, r#"{"rate_limit":{"primary_window":{"limit_window_seconds":604800,"used_percent":82,"reset_at":1234},"secondary_window":{"limit_window_seconds":18000,"used_percent":36,"reset_at":5678}}}"#.into()),
        ]).await;
        let auth = Auth::fixture(store, url.clone());
        let limits = auth
            .fetch_limits(&format!("{url}/wham/usage"))
            .await
            .unwrap();
        task.await.unwrap();
        let first = received.recv().await.unwrap().to_ascii_lowercase();
        assert!(first.starts_with("get /wham/usage "));
        assert!(first.contains("authorization: bearer old\r\n"));
        assert!(first.contains("chatgpt-account-id: workspace\r\n"));
        assert!(
            received
                .recv()
                .await
                .unwrap()
                .starts_with("POST /oauth/token ")
        );
        assert!(
            received
                .recv()
                .await
                .unwrap()
                .to_ascii_lowercase()
                .contains("authorization: bearer new\r\n")
        );
        assert_eq!(
            limits.five_hour,
            Some(Window {
                remaining: 64,
                resets_at: Some(5678)
            })
        );
        assert_eq!(
            limits.weekly,
            Some(Window {
                remaining: 18,
                resets_at: Some(1234)
            })
        );
    }

    #[test]
    fn unreported_is_not_exhausted_and_other_durations_are_not_mislabeled() {
        let parse = |s| serde_json::from_str::<Usage>(s).unwrap().limits();
        let limits = parse(r#"{"plan_type":"pro","rate_limit":{"primary_window":{"limit_window_seconds":86400,"used_percent":20},"secondary_window":{"limit_window_seconds":604800,"used_percent":100}}}"#).unwrap();
        assert_eq!(limits.plan_type.as_deref(), Some("pro"));
        assert_eq!(limits.five_hour, None);
        assert_eq!(
            limits.weekly,
            Some(Window {
                remaining: 0,
                resets_at: None
            })
        );
        assert_eq!(
            parse(r#"{"rate_limit":null}"#).unwrap(),
            AccountLimits::default()
        );
        assert!(parse(r#"{"rate_limit":{"primary_window":{"limit_window_seconds":18000,"used_percent":101}}}"#).is_err());
    }
}
