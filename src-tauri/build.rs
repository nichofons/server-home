use std::{env, fs, path::Path};

const MINE: &str = "src/default-servers.json";
const EXAMPLE: &str = "src/default-servers.example.json";

fn main() {
    // My own server list is not in git, so a fresh clone builds with the example.
    let source = if Path::new(MINE).exists() {
        MINE
    } else {
        EXAMPLE
    };
    let target = Path::new(&env::var("OUT_DIR").unwrap()).join("default-servers.json");
    fs::copy(source, target).unwrap();
    println!("cargo:rerun-if-changed={MINE}");
    println!("cargo:rerun-if-changed={EXAMPLE}");

    tauri_build::build()
}
