//! `SystemTime` as signed nanoseconds since the Unix epoch, stored as text in `meta`.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::SyncError;

pub(super) fn encode(t: SystemTime) -> String {
    let nanos: i128 = match t.duration_since(UNIX_EPOCH) {
        Ok(after) => after.as_nanos() as i128,
        Err(before) => -(before.duration().as_nanos() as i128),
    };
    nanos.to_string()
}

pub(super) fn decode(text: &str) -> Result<SystemTime, SyncError> {
    let nanos: i128 = text.parse().map_err(|_| SyncError::Corrupt(format!("bad timestamp {text:?}")))?;
    let magnitude = Duration::from_nanos_u128(nanos.unsigned_abs());
    Ok(if nanos >= 0 { UNIX_EPOCH + magnitude } else { UNIX_EPOCH - magnitude })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timestamps_round_trip_on_both_sides_of_the_epoch() {
        for t in
            [UNIX_EPOCH, UNIX_EPOCH + Duration::new(1_700_000_000, 123_456_789), UNIX_EPOCH - Duration::new(86_400, 1)]
        {
            assert_eq!(decode(&encode(t)).unwrap(), t);
        }
    }
}
