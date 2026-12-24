//! Puts `memory.x` on the linker search path and adds the cortex-m-rt and
//! defmt linker scripts.
//!
//! It also embeds the room unit's images of the same release, one for each
//! board, which the coordinator passes down to its units (§12.7: one release
//! file): the binaries that `HEATBUS_ROOM_UNIT_BIN` (the Pico 2 room unit,
//! `heatbus-room-unit`) and `HEATBUS_ROOM_UNIT_AMOLED_BIN` (the AMOLED room
//! unit, `heatbus-room-unit-amoled`) name, each made by
//! `rust-objcopy -O binary` from its ELF, as it is: the firmware flags it for
//! try before you buy and hashes it at start-up
//! (`heatbus_node::update::image::Image`). Without a variable the
//! coordinator carries no image for that board, and updates no unit of it.
//!
//! And it builds the admin page (`admin-page/`, `docs/notes/admin-page.md`)
//! and embeds its bundle as a table of files (`admin_page.rs` in `OUT_DIR`,
//! `heatbus_node::admin::page::File`s): `npm ci` where `node_modules` is
//! missing or older than the lockfile, then `npm run build` into `OUT_DIR`.
//! A file is embedded gzipped where the build gzipped it. Cargo runs this
//! again only where the app's sources, its manifest or its lockfile
//! changed, so an untouched page costs a firmware build nothing; but a
//! build needs Node.js and npm.

use std::env;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR"));
    fs::write(out.join("memory.x"), include_bytes!("memory.x")).expect("writing memory.x");
    println!("cargo:rustc-link-search={}", out.display());
    println!("cargo:rerun-if-changed=memory.x");

    println!("cargo:rustc-link-arg-bins=--nmagic");
    println!("cargo:rustc-link-arg-bins=-Tlink.x");
    println!("cargo:rustc-link-arg-bins=-Tdefmt.x");

    for (var, file) in
        [("HEATBUS_ROOM_UNIT_BIN", "room-unit-pico2.bin"), ("HEATBUS_ROOM_UNIT_AMOLED_BIN", "room-unit-amoled-175.bin")]
    {
        println!("cargo:rerun-if-env-changed={var}");
        let image = match env::var_os(var) {
            Some(path) => {
                let path = PathBuf::from(path);
                println!("cargo:rerun-if-changed={}", path.display());
                fs::read(&path).unwrap_or_else(|e| panic!("reading {}: {e}", path.display()))
            }
            None => Vec::new(),
        };
        fs::write(out.join(file), &image).unwrap_or_else(|e| panic!("writing {file}: {e}"));
    }

    admin_page(&out);
}

/// What the admin page's build reads: a change to any of them builds it again.
const ADMIN_PAGE_SOURCES: &[&str] = &[
    "src",
    "public",
    "index.html",
    "package.json",
    "package-lock.json",
    "vite.config.ts",
    "svelte.config.js",
    "tsconfig.json",
];

/// Build the admin page into `out` and write the table of its files.
fn admin_page(out: &Path) {
    let manifest = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let app = manifest.join("../../admin-page").canonicalize().expect("admin-page/ beside firmware/");
    for source in ADMIN_PAGE_SOURCES {
        println!("cargo:rerun-if-changed={}", app.join(source).display());
    }

    let modified = |path: &Path| fs::metadata(path).and_then(|m| m.modified()).ok();
    let installed = modified(&app.join("node_modules/.package-lock.json"));
    if installed.is_none() || installed < modified(&app.join("package-lock.json")) {
        npm(&app, &["ci", "--no-audit", "--no-fund"], None);
    }
    let dist = out.join("admin-page");
    npm(&app, &["run", "build"], Some(&dist));

    let mut table = String::from("&[\n");
    let mut paths = Vec::new();
    walk(&dist, &mut paths);
    paths.sort();
    for path in paths.iter().filter(|p| p.extension().is_none_or(|e| e != "gz")) {
        let served = path.strip_prefix(&dist).expect("under dist").to_str().expect("a UTF-8 path").replace('\\', "/");
        let gz = PathBuf::from(format!("{}.gz", path.display()));
        let (file, gzip) = if gz.exists() { (gz, true) } else { (path.clone(), false) };
        writeln!(
            table,
            "    heatbus_node::admin::page::File {{ path: \"/{served}\", body: include_bytes!({:?}), gzip: {gzip} }},",
            file.display().to_string()
        )
        .expect("writing to a string");
    }
    // Which page this is, for the feed's `hello`: what its entry loads.
    let entry = fs::read_to_string(dist.join("index.html")).expect("the page's entry");
    let mut loads: Vec<String> = paths
        .iter()
        .filter(|p| p.extension().is_some_and(|e| e == "js" || e == "css"))
        .map(|p| format!("/{}", p.strip_prefix(&dist).expect("under dist").to_str().expect("a UTF-8 path")))
        .filter(|p| entry.contains(p.as_str()))
        .collect();
    loads.sort();
    assert!(!loads.is_empty(), "the page's entry loads no script");
    // The page names itself by its script and its stylesheet alone (`pageId`):
    // were more named here, every page would take itself for another.
    assert!(!entry.contains("modulepreload"), "the page is one script; else teach `pageId` in `App.svelte` the rest");
    fs::write(out.join("admin_page_id.txt"), loads.join(" ")).expect("writing admin_page_id.txt");

    table.push(']');
    fs::write(out.join("admin_page.rs"), table).expect("writing admin_page.rs");
}

/// Run npm in `app` with `args`, its build's output in `dist` where given.
fn npm(app: &Path, args: &[&str], dist: Option<&Path>) {
    let mut command = Command::new("npm");
    // Its output to the build's log: a build script's stdout is Cargo's.
    command.args(args).current_dir(app).stdout(std::io::stderr());
    if let Some(dist) = dist {
        command.env("HEATBUS_ADMIN_PAGE_OUT", dist);
    }
    let status =
        command.status().unwrap_or_else(|e| panic!("running npm {args:?} (the admin page needs Node.js and npm): {e}"));
    assert!(status.success(), "npm {args:?} in {} failed: {status}", app.display());
}

/// Every file under `dir`, into `files`.
fn walk(dir: &Path, files: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).unwrap_or_else(|e| panic!("reading {}: {e}", dir.display())) {
        let path = entry.expect("a directory entry").path();
        if path.is_dir() { walk(&path, files) } else { files.push(path) }
    }
}
