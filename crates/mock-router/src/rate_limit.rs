//! Rate limiter helpers shared by mock and auth routes.

use std::time::Duration;

use governor::NotUntil;
use governor::clock::{Clock, DefaultClock};

/// Clock instant used by the default keyed limiters.
pub type DefaultInstant = <DefaultClock as Clock>::Instant;

/// How long until the limiter will allow the next request.
pub fn wait_for_not_until(not_until: &NotUntil<DefaultInstant>) -> Duration {
    not_until.wait_time_from(DefaultClock::default().now())
}

/// Converts a wait duration into a `Retry-After` value in whole seconds, at least 1.
pub fn retry_after_secs(wait: Duration) -> u64 {
    let secs = wait.as_secs() + u64::from(wait.subsec_nanos() > 0);
    secs.max(1)
}
