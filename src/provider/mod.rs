//! Failure and billing data shared by authentication and inference requests.
mod charges;
mod failure;
mod retry;

pub(crate) use charges::quantity;
pub(crate) use failure::quota_exhausted;
pub(crate) use retry::retry_delay;
use std::time::Duration;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FailureKind {
    Temporary,
    Empty,
    Context,
    Length,
    Terminal,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FailureReason {
    RateLimited,
    RejectedKey,
}

#[derive(Clone, Debug)]
pub struct Failure {
    pub kind: FailureKind,
    pub reason: Option<FailureReason>,
    pub message: String,
    /// Diagnostic without a consumer-specific next-step hint, when one exists.
    pub diagnostic: Option<String>,
    pub retry_after: Option<Duration>,
    pub charges: Option<Box<Charges>>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Charges {
    pub providers: Vec<String>,
    pub requests: usize,
    pub priced: usize,
    pub cost: f64,
    pub cached: usize,
    pub cache_written: usize,
    pub byok: bool,
    pub upstream: f64,
}
