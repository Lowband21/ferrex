fn main() {
    // migrate! tracks existing files; Cargo must also notice newly added ones.
    println!("cargo:rerun-if-changed=migrations");
}
