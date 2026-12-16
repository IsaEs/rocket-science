//! Desktop notifications (Windows toast, macOS Notification Center, Linux D-Bus).

/// Shows a desktop notification. Failures are logged, never fatal.
pub async fn show(summary: String, body: String) {
    let result = tokio::task::spawn_blocking(move || {
        notify_rust::Notification::new()
            .appname("ted")
            .summary(&summary)
            .body(&body)
            .show()
            .map(|_| ())
    })
    .await;
    match result {
        Ok(Ok(())) => {}
        Ok(Err(error)) => eprintln!("Cannot show notification: {error}"),
        Err(error) => eprintln!("Cannot show notification: {error}"),
    }
}
