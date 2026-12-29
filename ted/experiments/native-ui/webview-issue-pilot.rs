#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

// Copied into ted/examples only in the disposable hosted runner checkout.
// Uses existing TED-locked Tauri/Axum dependencies, not TED product UI/daemon.
use axum::{
    Json, Router,
    extract::DefaultBodyLimit,
    http::StatusCode,
    response::Html,
    routing::{get, post},
};
use serde_json::Value;
use std::{net::TcpListener, path::PathBuf};
use tauri::{WebviewUrl, WebviewWindowBuilder};

const TEMPLATE: &str = include_str!("../experiments/native-ui/webview-issue-pilot.html");

fn main() {
    let mut args = std::env::args_os().skip(1);
    let fixture = PathBuf::from(args.next().expect("fixture path"));
    let profile = PathBuf::from(args.next().expect("disposable WebView profile"));
    assert!(
        !profile.exists(),
        "profile must be a new disposable directory"
    );
    let bytes = std::fs::read(fixture).expect("read synthetic fixture");
    assert!(bytes.len() <= 1024 * 1024);
    let fixture = String::from_utf8(bytes).expect("fixture UTF-8");
    assert!(
        !fixture.contains('<'),
        "synthetic fixture contains unexpected delimiter"
    );
    let data: Value = serde_json::from_str(&fixture).expect("fixture JSON");
    assert!(matches!(
        data["tasks"].as_array().map(Vec::len),
        Some(500 | 2000)
    ));
    let html = TEMPLATE.replace("__FIXTURE_JSON__", &fixture);
    let mut nonce = [0u8; 16];
    getrandom::fill(&mut nonce).expect("fixture route nonce");
    let route = format!(
        "/fixture-{}",
        nonce.iter().map(|b| format!("{b:02x}")).collect::<String>()
    );
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("loopback listener");
    listener.set_nonblocking(true).expect("listener policy");
    let url = format!(
        "http://127.0.0.1:{}{route}",
        listener.local_addr().unwrap().port()
    );
    let url = url.parse().expect("local URL");
    let event_route = format!("{route}/event");
    let router = Router::new()
        .route(&route, get(move || async move { Html(html) }))
        .route(
            &event_route,
            post(|Json(value): Json<Value>| async move {
                // The runner verifies exact sequence, operation and state.
                println!("PILOT {value}");
                StatusCode::NO_CONTENT
            }),
        )
        .layer(DefaultBodyLimit::max(4096));
    std::thread::spawn(move || {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async move {
                let listener = tokio::net::TcpListener::from_std(listener).unwrap();
                axum::serve(listener, router).await.expect("fixture server");
            });
    });
    tauri::Builder::default()
        .setup(move |app| {
            WebviewWindowBuilder::new(app, "pilot", WebviewUrl::External(url))
                .title("WebView issue fixture")
                .inner_size(1280., 820.)
                .focused(true)
                .data_directory(profile)
                .build()?;
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("native WebView fixture");
}
