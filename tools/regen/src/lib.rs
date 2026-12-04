//! The heatbus register generator: `spec/registers.toml` → Rust definitions
//! and the Markdown reference. See the comment at the top of the spec for its
//! schema; [`spec::Spec::validate`] for the rules it must satisfy.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

pub mod markdown;
pub mod rust;
pub mod spec;

/// Files the generator owns, relative to the repository root.
pub const SPEC: &str = "spec/registers.toml";
pub const RUST_OUT: &str = "crates/registers/src/generated.rs";
pub const MARKDOWN_OUT: &str = "docs/registers.md";

pub struct Outputs {
    pub rust: String,
    pub markdown: String,
}

impl Outputs {
    /// `(path relative to the repo root, contents)` of every generated file.
    pub fn files(&self) -> [(&'static str, &str); 2] {
        [(RUST_OUT, &self.rust), (MARKDOWN_OUT, &self.markdown)]
    }
}

pub fn generate(spec_src: &str) -> Result<Outputs> {
    let spec = spec::Spec::parse(spec_src)?;
    Ok(Outputs { rust: rust::generate(&spec), markdown: markdown::generate(&spec) })
}

/// The repository root, from this crate's location in it.
pub fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// Generate from the spec in `root`.
pub fn generate_in(root: &Path) -> Result<Outputs> {
    let path = root.join(SPEC);
    let src = std::fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
    generate(&src)
}

/// Generated files whose contents on disk differ from `outputs`.
pub fn stale_files(root: &Path, outputs: &Outputs) -> Vec<&'static str> {
    outputs
        .files()
        .into_iter()
        .filter(|(rel, want)| std::fs::read_to_string(root.join(rel)).ok().as_deref() != Some(*want))
        .map(|(rel, _)| rel)
        .collect()
}
