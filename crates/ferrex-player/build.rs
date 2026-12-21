//! Windows gives a program's main thread 1 MiB of stack, where Linux gives 8 MiB, and the player
//! overflows 1 MiB while it starts (found by scripts/qa/windows-vm). Reserve 16 MiB for the
//! player on Windows. It is address space only: Windows commits stack pages as they are touched.

const WINDOWS_MAIN_STACK: u64 = 16 << 20;

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        println!("cargo::rustc-link-arg-bins=/STACK:{WINDOWS_MAIN_STACK}");
    } else {
        println!("cargo::rustc-link-arg-bins=-Wl,--stack,{WINDOWS_MAIN_STACK}");
    }
}
