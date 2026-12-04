//! `cargo run -p heatbus-regen` rewrites the generated files from the spec.
//! `cargo run -p heatbus-regen -- --check` only reports whether they are stale.

use std::process::ExitCode;

use anyhow::{Context, Result};

fn main() -> Result<ExitCode> {
    let check = match std::env::args().nth(1).as_deref() {
        None => false,
        Some("--check") => true,
        Some(_) => {
            eprintln!("usage: heatbus-regen [--check]");
            return Ok(ExitCode::from(2));
        }
    };

    let root = heatbus_regen::repo_root();
    let outputs = heatbus_regen::generate_in(&root)?;
    let stale = heatbus_regen::stale_files(&root, &outputs);

    if check {
        for rel in &stale {
            eprintln!("stale: {rel}");
        }
        return Ok(if stale.is_empty() { ExitCode::SUCCESS } else { ExitCode::FAILURE });
    }

    for (rel, contents) in outputs.files() {
        if stale.contains(&rel) {
            let path = root.join(rel);
            std::fs::write(&path, contents).with_context(|| format!("writing {}", path.display()))?;
            println!("wrote {rel}");
        } else {
            println!("unchanged {rel}");
        }
    }
    Ok(ExitCode::SUCCESS)
}
