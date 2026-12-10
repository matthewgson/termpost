// Compiles the Swift EventKit helper and embeds it into the termpost binary.
// At runtime the helper is extracted to ~/Library/Application Support/termpost/
// (only when its contents change), so `cargo install` yields a single binary.

use std::{env, path::PathBuf, process::Command};

fn main() {
    println!("cargo:rerun-if-changed=helper/calhelper.swift");
    println!("cargo:rerun-if-changed=helper/Info.plist");
    println!("cargo:rerun-if-changed=helper/msghelper.swift");

    let out = PathBuf::from(env::var("OUT_DIR").unwrap()).join("termpost-calhelper");
    let status = Command::new("swiftc")
        .args(["-O", "helper/calhelper.swift", "-o"])
        .arg(&out)
        .args([
            "-Xlinker", "-sectcreate", "-Xlinker", "__TEXT", "-Xlinker", "__info_plist", "-Xlinker",
            "helper/Info.plist",
        ])
        .status()
        .expect("failed to run swiftc (install the Xcode command line tools)");
    assert!(status.success(), "swiftc failed to build helper/calhelper.swift");

    // Ad-hoc sign with a stable identifier so the Calendar permission sticks.
    let _ = Command::new("codesign")
        .args(["--force", "--sign", "-", "--identifier", "dev.termpost.calhelper"])
        .arg(&out)
        .status();

    // The Messages helper (accessibility actions in Messages.app).
    let out = PathBuf::from(env::var("OUT_DIR").unwrap()).join("termpost-msghelper");
    let status = Command::new("swiftc")
        .args(["-O", "helper/msghelper.swift", "-o"])
        .arg(&out)
        .status()
        .expect("failed to run swiftc (install the Xcode command line tools)");
    assert!(status.success(), "swiftc failed to build helper/msghelper.swift");
    let _ = Command::new("codesign")
        .args(["--force", "--sign", "-", "--identifier", "dev.termpost.msghelper"])
        .arg(&out)
        .status();
}
