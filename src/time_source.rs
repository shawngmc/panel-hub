//! Wall-clock source. A trait so tests can pin the time.

use chrono::{DateTime, Utc};

pub trait TimeSource: Send + Sync {
    fn now_utc(&self) -> DateTime<Utc>;
}

pub struct SystemTimeSource;

impl TimeSource for SystemTimeSource {
    fn now_utc(&self) -> DateTime<Utc> {
        Utc::now()
    }
}
