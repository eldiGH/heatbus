//! The heatbus register generator: `spec/registers.toml` → Rust definitions
//! and the Markdown reference. See the comment at the top of the spec for its
//! schema, and `spec::Spec::validate` for the rules it must satisfy.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

mod markdown;
mod rust;
mod spec;

/// The spec, relative to the repository root.
pub const SPEC: &str = "spec/registers.toml";
/// The generated Rust tables, relative to the repository root.
pub const RUST_OUT: &str = "crates/registers/src/generated.rs";
/// The generated reference, relative to the repository root.
pub const MARKDOWN_OUT: &str = "docs/registers.md";

/// What the generator makes from the spec.
pub struct Outputs {
    /// The contents of [`RUST_OUT`].
    pub rust: String,
    /// The contents of [`MARKDOWN_OUT`].
    pub markdown: String,
}

impl Outputs {
    /// `(path relative to the repo root, contents)` of every generated file.
    pub fn files(&self) -> [(&'static str, &str); 2] {
        [(RUST_OUT, &self.rust), (MARKDOWN_OUT, &self.markdown)]
    }
}

/// The generated files for the spec `spec_src`, once it parses and passes
/// validation.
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
