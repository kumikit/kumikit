//! Embeds the repository's `contracts/*.json` schemas so `kumikit plugin check` and
//! install wording know built-in contract titles and schemas without naming any contract
//! in crate source code.

use std::path::Path;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let manifest_dir = std::env::var("CARGO_MANIFEST_DIR")?;
    let contracts_dir = Path::new(&manifest_dir).join("../../contracts");
    println!("cargo:rerun-if-changed={}", contracts_dir.display());

    let mut files = Vec::new();
    if let Ok(entries) = std::fs::read_dir(&contracts_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) == Some("json")
                && let Some(stem) = path.file_stem().and_then(|s| s.to_str())
            {
                println!("cargo:rerun-if-changed={}", path.display());
                files.push((stem.to_owned(), path));
            }
        }
    }
    files.sort_by(|a, b| a.0.cmp(&b.0));

    let mut out = String::from("pub const BUILTIN_CONTRACTS: &[(&str, &str)] = &[\n");
    for (id, path) in files {
        let abs = path.canonicalize().unwrap_or(path);
        out.push_str(&format!(
            "    ({id:?}, include_str!({:?})),\n",
            abs.to_string_lossy()
        ));
    }
    out.push_str("];\n");

    let out_dir = std::env::var("OUT_DIR")?;
    std::fs::write(Path::new(&out_dir).join("builtin_contracts.rs"), out)?;
    Ok(())
}
