use std::{env, fs, io::Write, process};

fn main() {
    let args: Vec<_> = env::args().skip(1).collect();
    assert_eq!(&args[..2], &["--json", "--fresh"]);
    if args.last().map(String::as_str) == Some("capabilities") {
        println!(
            r#"{{"schema":"radar.capabilities","schema_version":1,"commands":[
            {{"path":"oc pods","access":"read","options":["namespace"]}},
            {{"path":"oc logs","access":"read","options":["namespace","tail","container"]}}]}}"#
        );
        return;
    }
    let mut log = fs::OpenOptions::new().create(true).append(true).open("pod-requests").unwrap();
    writeln!(log, "{}", args.join(" ")).unwrap();
    if args.windows(2).any(|w| w == ["oc", "pods"]) {
        assert!(args.ends_with(&["-n".into(), "demo".into()]));
        if std::path::Path::new("pod-auth-failure").exists() {
            eprintln!("OpenShift OAuth giriş reddedildi (HTTP 403 Forbidden); etkileşimli SSO/MFA desteklenmez");
            process::exit(1);
        }
        let valid = r#"{"metadata":{"name":"demo-pod"},"status":{"phase":"Running"},"spec":{"containers":[{"name":"app"},{"name":"sidecar"}],"initContainers":[{"name":"init"}],"ephemeralContainers":[{"name":"debugger"}]}}"#;
        let invalid = if std::path::Path::new("pod-partial-list").exists() {
            r#",{"metadata":{"name":"bad..pod"},"spec":{"containers":[{"name":"app"}]}}"#
        } else {
            ""
        };
        println!(r#"{{"items":[{valid}{invalid}]}}"#);
    } else if args.windows(2).any(|w| w == ["oc", "logs"]) {
        let pod = args.iter().position(|a| a == "logs").unwrap()+1;
        assert_eq!(args[pod], "demo-pod");
        assert!(args.windows(2).any(|w| w == ["-n", "demo"]));
        assert!(args.windows(2).any(|w| w == ["--tail", "100"]));
        if args.windows(2).any(|w| w == ["--container", "sidecar"]) {
            println!(r#"{{"pod":"demo-pod","namespace":"demo","logs":"SIDECAR"}}"#);
        } else if args.windows(2).any(|w| w == ["--container", "init"]) {
            println!(r#"{{"pod":"demo-pod","namespace":"demo","logs":"INIT"}}"#);
        } else if !args.iter().any(|a| a == "--container") {
            println!(r#"{{"pod":"demo-pod","namespace":"demo","logs":"DEFAULT"}}"#);
        } else {
            panic!("unexpected container arguments");
        }
    } else {
        panic!("unexpected command");
    }
}
