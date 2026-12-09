pub(crate) mod http_push;

use std::time::{Instant, SystemTime, UNIX_EPOCH};

pub(super) fn ingress_time() -> (Instant, i64) {
    let instant = Instant::now();
    let unix_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis().min(i64::MAX as u128) as i64);
    (instant, unix_ms)
}
