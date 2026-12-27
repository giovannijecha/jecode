use super::{Failure, FailureKind};

/// Explicit billing or plan exhaustion, not a short-lived request rate limit.
pub(crate) fn quota_exhausted(code: &str) -> bool {
    matches!(
        code,
        "insufficient_quota"
            | "quota_exceeded"
            | "billing_hard_limit_reached"
            | "subscription_sharing_usage_limit_exceeded"
    )
}

impl Failure {
    pub fn temporary(message: impl Into<String>) -> Self {
        Self {
            kind: FailureKind::Temporary,
            reason: None,
            message: message.into(),
            diagnostic: None,
            retry_after: None,
            charges: None,
        }
    }
}

impl From<String> for Failure {
    fn from(message: String) -> Self {
        Self {
            kind: FailureKind::Terminal,
            reason: None,
            message,
            diagnostic: None,
            retry_after: None,
            charges: None,
        }
    }
}

impl From<&str> for Failure {
    fn from(message: &str) -> Self {
        message.to_string().into()
    }
}
