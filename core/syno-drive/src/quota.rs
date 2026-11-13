//! `SYNO.SynologyDrive.Info` `quota` (spec 2611.0004, "NAS 空間配額").

use drive_model::{DriveError, Quota};
use serde_json::Value;

use crate::api_info::INFO_QUOTA;
use crate::auth::Session;
use crate::error::unexpected;

pub(crate) async fn quota(session: &Session) -> Result<Option<Quota>, DriveError> {
    let Some(path) = session.paths().optional_path(INFO_QUOTA) else {
        tracing::debug!("the NAS does not list the quota API");
        return Ok(None);
    };
    let data = session.control_get(INFO_QUOTA, path).await?;
    home_quota(&data).map_err(|detail| unexpected(INFO_QUOTA, detail))
}

fn home_quota(data: &Value) -> Result<Option<Quota>, String> {
    let shares = data.get("share_list").and_then(Value::as_array).ok_or("share_list is not an array")?;
    let Some(home) = shares.iter().find(|share| is_home(share)) else { return Ok(None) };
    Ok(Some(Quota { quota_mb: megabytes(home, "quota")?, used_mb: megabytes(home, "used")? }))
}

fn is_home(share: &Value) -> bool {
    match share.get("is_home") {
        Some(Value::Bool(flag)) => *flag,
        Some(Value::Number(number)) => number.as_f64().is_some_and(|n| n != 0.0),
        Some(Value::String(text)) => text == "true" || text == "1",
        _ => false,
    }
}

/// A JSON number or a numeric string. The NAS sends fractional sizes (measured for `share_used`);
/// the fraction is dropped. Anything else is an error, never 0.
fn megabytes(share: &Value, field: &str) -> Result<u64, String> {
    let number = match share.get(field) {
        Some(Value::Number(number)) => number.as_f64(),
        Some(Value::String(text)) => text.trim().parse::<f64>().ok(),
        _ => None,
    };
    match number {
        Some(n) if n.is_finite() && n >= 0.0 => Ok(n as u64),
        _ => Err(format!("{field} is not a size")),
    }
}
