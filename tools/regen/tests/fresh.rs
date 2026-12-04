//! The generated files must match the spec. If this fails, run
//! `cargo run -p heatbus-regen` and commit the result.

#[test]
fn generated_files_match_the_spec() {
    let root = heatbus_regen::repo_root();
    let outputs = heatbus_regen::generate_in(&root).expect("spec must be valid");
    let stale = heatbus_regen::stale_files(&root, &outputs);
    assert!(stale.is_empty(), "stale generated files {stale:?}: run `cargo run -p heatbus-regen`");
}
