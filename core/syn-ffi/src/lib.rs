use sha2::{Digest, Sha256};

uniffi::setup_scaffolding!();

/// Computes the SHA-256 of `input` on the tokio blocking pool and returns it as lowercase hex.
///
/// Panics when polled outside a tokio runtime. The UniFFI FFI path supplies the runtime;
/// a direct Rust call does not.
#[uniffi::export(async_runtime = "tokio")]
pub async fn digest(input: String) -> String {
    tokio::task::spawn_blocking(move || hex::encode(Sha256::digest(input.as_bytes())))
        .await
        .expect("digest task panicked")
}

#[cfg(test)]
mod tests {
    use super::digest;
    use std::panic::{AssertUnwindSafe, catch_unwind};

    const SHA256_ABC: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";

    #[tokio::test]
    async fn digest_inside_tokio_runtime_returns_sha256_hex() {
        let hex = digest("abc".to_owned()).await;

        assert_eq!(hex, SHA256_ABC);
    }

    #[test]
    fn digest_outside_tokio_runtime_panics() {
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            futures_executor::block_on(digest("abc".to_owned()))
        }));

        let payload = outcome.expect_err("digest must panic without a tokio runtime");
        let message = payload
            .downcast_ref::<String>()
            .map(String::as_str)
            .or_else(|| payload.downcast_ref::<&str>().copied())
            .unwrap_or_default();
        assert!(
            message.contains("Tokio 1.x runtime"),
            "unexpected panic message: {message}"
        );
    }
}
