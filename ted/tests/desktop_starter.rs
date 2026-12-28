//! The windowless desktop starter on real Windows: GUI subsystem, starts the
//! sibling ted.exe detached (no console for the child) and passes the arguments.
#![cfg(windows)]

use std::{path::Path, process::Command, time::Duration};

const FAKE_TED: &str = r#"
#[link(name = "kernel32")]
unsafe extern "system" { fn GetConsoleProcessList(list: *mut u32, count: u32) -> u32; }
fn main() {
    let mut list = [0u32; 2];
    let attached = unsafe { GetConsoleProcessList(list.as_mut_ptr(), 2) };
    let args: Vec<String> = std::env::args().skip(1).collect();
    std::fs::write("started.txt", format!("console={attached} args={}", args.join(" "))).unwrap();
}
"#;

fn subsystem(exe: &Path) -> u16 {
    let bytes = std::fs::read(exe).unwrap();
    let pe = u32::from_le_bytes(bytes[0x3c..0x40].try_into().unwrap()) as usize;
    u16::from_le_bytes(bytes[pe + 24 + 68..pe + 24 + 70].try_into().unwrap())
}

#[test]
fn starter_is_windowless_and_starts_ted_detached_with_the_arguments() {
    let starter = Path::new(env!("CARGO_BIN_EXE_ted-desktop"));
    assert_eq!(
        subsystem(starter),
        2,
        "ted-desktop must be a GUI subsystem program"
    );
    assert_eq!(
        subsystem(Path::new(env!("CARGO_BIN_EXE_ted"))),
        3,
        "the CLI stays a console program"
    );

    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("fake.rs"), FAKE_TED).unwrap();
    let ok = Command::new("rustc")
        .args(["--edition=2021", "fake.rs", "-o", "ted.exe"])
        .current_dir(dir.path())
        .status()
        .unwrap();
    assert!(ok.success());
    let copy = dir.path().join("ted-desktop.exe");
    std::fs::copy(starter, &copy).unwrap();

    let status = Command::new(&copy)
        .args(["--hidden"])
        .current_dir(dir.path())
        .status()
        .unwrap();
    assert!(status.success());
    let marker = dir.path().join("started.txt");
    for _ in 0..100 {
        if marker.is_file()
            && !std::fs::read_to_string(&marker)
                .unwrap_or_default()
                .is_empty()
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    assert_eq!(
        std::fs::read_to_string(&marker).unwrap(),
        "console=0 args=desktop --hidden"
    );

    let out = Command::new(&copy).arg("--version").output().unwrap();
    assert!(String::from_utf8_lossy(&out.stdout).starts_with("ted-desktop "));
}
