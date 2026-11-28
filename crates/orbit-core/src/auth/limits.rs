//! Account-wide ChatGPT limits, independent of per-session token accounting.
use super::Auth;
use anyhow::{Result, ensure};
use chrono::{DateTime, Utc};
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

#[derive(Debug, Clone, Deserialize)]
pub struct ResetCredit {
    pub id: String,
    pub title: Option<String>,
    pub expires_at: Option<DateTime<Utc>>,
    status: String,
}

impl ResetCredit {
    pub fn available_at(&self, now: DateTime<Utc>) -> bool {
        self.status == "available" && self.expires_at.is_none_or(|expiry| expiry > now)
    }
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResetOutcome {
    Reset,
    AlreadyRedeemed,
    NothingToReset,
    NoCredit,
}

impl Auth {
    pub async fn account_limits(self: &Arc<Self>) -> Result<AccountLimits> {
        self.account_request(|| self.client.get(format!("{}/usage", self.wham)))
            .await?
            .json::<Usage>()
            .await?
            .limits()
    }

    pub async fn reset_credits(self: &Arc<Self>) -> Result<Vec<ResetCredit>> {
        #[derive(Deserialize)]
        struct Credits {
            credits: Vec<ResetCredit>,
        }
        let mut credits = self
            .account_request(|| {
                self.client
                    .get(format!("{}/rate-limit-reset-credits", self.wham))
            })
            .await?
            .json::<Credits>()
            .await?
            .credits;
        let now = Utc::now();
        credits.retain(|credit| credit.available_at(now));
        // Show the earliest expiry first, and non-expiring credits last.
        credits.sort_by_key(|credit| (credit.expires_at.is_none(), credit.expires_at));
        Ok(credits)
    }

    pub async fn use_reset(
        self: &Arc<Self>,
        credit_id: &str,
        request_id: &str,
    ) -> Result<ResetOutcome> {
        #[derive(Deserialize)]
        struct Outcome {
            code: ResetOutcome,
        }
        Ok(self
            .account_request(|| {
                self.client
                    .post(format!("{}/rate-limit-reset-credits/consume", self.wham))
                    .json(&serde_json::json!({
                        "credit_id": credit_id,
                        "redeem_request_id": request_id,
                    }))
            })
            .await?
            .json::<Outcome>()
            .await?
            .code)
    }

    async fn account_request(
        self: &Arc<Self>,
        request: impl Fn() -> reqwest::RequestBuilder,
    ) -> Result<reqwest::Response> {
        let mut credentials = self.token(None).await?;
        let mut refreshed = false;
        loop {
            let mut request = request()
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
            return Ok(response.error_for_status()?);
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
        let auth = Auth::fixture(store, url);
        let limits = auth.account_limits().await.unwrap();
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

    #[tokio::test]
    async fn lists_usable_resets_by_expiry_and_spends_the_selected_credit() {
        use crate::test_support::{authenticated_store, header};
        let temp = tempfile::tempdir().unwrap();
        let (url, mut received, task) = server([
            (200, r#"{"credits":[
                {"id":"permanent","status":"available","expires_at":null},
                {"id":"used","status":"redeemed"},
                {"id":"next","status":"available","title":"Full reset","expires_at":"2099-08-30T15:00:00+03:00"},
                {"id":"expired","status":"available","expires_at":"2000-01-01T00:00:00Z"}
            ],"available_count":2}"#.into()),
            (200, r#"{"code":"already_redeemed"}"#.into()),
        ]).await;
        let auth = Auth::fixture(authenticated_store(temp.path().into()), url);
        let credits = auth.reset_credits().await.unwrap();
        assert_eq!(
            credits.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(),
            ["next", "permanent"]
        );
        assert_eq!(credits[0].title.as_deref(), Some("Full reset"));
        assert_eq!(
            credits[0].expires_at.unwrap().to_rfc3339(),
            "2099-08-30T12:00:00+00:00"
        );
        assert_eq!(
            auth.use_reset(&credits[1].id, "attempt-1").await.unwrap(),
            ResetOutcome::AlreadyRedeemed
        );
        task.await.unwrap();
        assert!(
            received
                .recv()
                .await
                .unwrap()
                .starts_with("GET /wham/rate-limit-reset-credits ")
        );
        let post = received.recv().await.unwrap();
        assert!(post.starts_with("POST /wham/rate-limit-reset-credits/consume "));
        assert_eq!(header(&post, "ChatGPT-Account-Id"), Some("fixture"));
        let body =
            serde_json::from_str::<serde_json::Value>(post.split_once("\r\n\r\n").unwrap().1)
                .unwrap();
        assert_eq!(
            body,
            serde_json::json!({"credit_id":"permanent","redeem_request_id":"attempt-1"})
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
