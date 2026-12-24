//! The page's files (§4.9; `docs/notes/admin-page.md`, "The app"): the
//! app's bundle as the platform embeds it, found by the request's path and
//! answered with its head.
//!
//! The bundle is built from `admin-page/` (Svelte, by Vite) and each file
//! gzipped where that makes it smaller, by the build; the coordinator's
//! `build.rs` embeds the result, so the page is versioned and signed with
//! its firmware, and the board never compresses. A gzipped file is served
//! as it is, with `Content-Encoding: gzip`, to every browser: every one
//! accepts it, and the root keeps no plain copy (a proposal, 20.12.2026).
//!
//! **Caching:** the entry (`/`, `/index.html`) is `no-store`, so a new
//! release's page is taken at the next load; the files under `/assets/`
//! carry a hash of their bytes in their names (Vite's), so a browser keeps
//! them a year and never asks again: a reload then costs one request, not
//! five, on a root that serves two connections at once. Everything else
//! is `no-store` as the entry is: the app's manifest and icons, asked for
//! as it is installed, and the service worker (`/sw.js`), whose name must
//! stay, as a browser asks for the same one to see whether it changed.
//!
//! **The platform's contract:** for [`super::Answer::Page`], look the
//! request's target up ([`find`]); write [`write_head`] and, for a `GET`,
//! the file's bytes; where it is not found, answer
//! [`super::Error::NotFound`].

use core::fmt::{self, Write};

use crate::http::{Cache, Security};

/// One of the page's files.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct File {
    /// Its path, as requested: `/index.html`, `/assets/index-abc123.js`.
    pub path: &'static str,
    /// Its bytes, gzipped where [`File::gzip`].
    pub body: &'static [u8],
    /// Whether `body` is gzipped.
    pub gzip: bool,
}

/// Where Vite puts the files whose names carry their hash.
const ASSETS: &str = "/assets/";
/// The page's entry, served for `/`.
pub const ENTRY: &str = "/index.html";

impl File {
    /// Its `Content-Type`, by its extension.
    pub fn content_type(&self) -> &'static str {
        match self.path.rsplit_once('.').map(|(_, ext)| ext) {
            Some("html") => "text/html; charset=utf-8",
            Some("js") => "text/javascript; charset=utf-8",
            Some("css") => "text/css; charset=utf-8",
            Some("svg") => "image/svg+xml",
            Some("woff2") => "font/woff2",
            Some("json") => "application/json",
            Some("webmanifest") => "application/manifest+json",
            Some("png") => "image/png",
            Some("txt") => "text/plain; charset=utf-8",
            _ => "application/octet-stream",
        }
    }

    /// How long a browser may keep it.
    pub fn cache(&self) -> Cache {
        if self.path.starts_with(ASSETS) { Cache::Immutable } else { Cache::NoStore }
    }
}

/// The file of `files` that `target` asks for: its query dropped, `/` the
/// entry.
pub fn find<'a>(files: &'a [File], target: &str) -> Option<&'a File> {
    let path = target.split_once('?').map_or(target, |(p, _)| p);
    let path = if path == "/" { ENTRY } else { path };
    files.iter().find(|f| f.path == path)
}

/// Write the head of `file`'s 200: its type, encoding, length and how long
/// it may be kept, with the page's headers whose framing is
/// `frame_ancestors`; `close` where the connection ends after it.
pub fn write_head(out: &mut impl Write, file: &File, frame_ancestors: &str, close: bool) -> fmt::Result {
    let security = Security { frame_ancestors, cache: file.cache() };
    write!(out, "HTTP/1.1 200 OK\r\n{security}Content-Type: {}\r\n", file.content_type())?;
    if file.gzip {
        out.write_str("Content-Encoding: gzip\r\n")?;
    }
    if close {
        out.write_str("Connection: close\r\n")?;
    }
    write!(out, "Content-Length: {}\r\n\r\n", file.body.len())
}

#[cfg(test)]
mod tests {
    extern crate std;
    use std::string::String;

    use super::*;

    const FILES: &[File] = &[
        File { path: "/index.html", body: b"<!doctype html>", gzip: true },
        File { path: "/assets/index-Ab12.js", body: b"js", gzip: true },
        File { path: "/assets/inter-Cd34.woff2", body: b"font", gzip: false },
    ];

    #[test]
    fn the_entry_is_served_for_the_root_and_a_query_is_dropped() {
        assert_eq!(find(FILES, "/").map(|f| f.path), Some("/index.html"));
        assert_eq!(find(FILES, "/?from=ha").map(|f| f.path), Some("/index.html"));
        assert_eq!(find(FILES, "/index.html").map(|f| f.path), Some("/index.html"));
        assert_eq!(find(FILES, "/assets/index-Ab12.js?v=1").map(|f| f.path), Some("/assets/index-Ab12.js"));
        assert_eq!(find(FILES, "/favicon.ico"), None);
        assert_eq!(find(FILES, "/assets/"), None);
        assert_eq!(find(FILES, "/index.html/"), None);
    }

    #[test]
    fn a_gzipped_file_says_so_and_an_asset_is_kept_a_year() {
        let mut out = String::new();
        write_head(&mut out, &FILES[1], "'self'", false).unwrap();
        assert!(out.starts_with("HTTP/1.1 200 OK\r\n"), "{out}");
        assert!(out.contains("Content-Type: text/javascript; charset=utf-8\r\n"), "{out}");
        assert!(out.contains("Content-Encoding: gzip\r\n"), "{out}");
        assert!(out.contains("Cache-Control: public, max-age=31536000, immutable\r\n"), "{out}");
        assert!(out.contains("frame-ancestors 'self'\r\n"), "{out}");
        assert!(out.ends_with("Content-Length: 2\r\n\r\n"), "{out}");
        assert!(!out.contains("Connection: close"));
    }

    #[test]
    fn the_entry_is_never_kept_and_a_font_is_not_gzipped() {
        let mut out = String::new();
        write_head(&mut out, &FILES[0], "'self'", true).unwrap();
        assert!(out.contains("Cache-Control: no-store\r\n"), "{out}");
        assert!(out.contains("Content-Type: text/html; charset=utf-8\r\n"), "{out}");
        assert!(out.contains("Connection: close\r\n"), "{out}");
        let mut out = String::new();
        write_head(&mut out, &FILES[2], "'self'", false).unwrap();
        assert!(out.contains("Content-Type: font/woff2\r\n"), "{out}");
        assert!(!out.contains("Content-Encoding"), "{out}");
    }

    #[test]
    fn the_app_s_manifest_has_its_type_and_the_worker_is_never_kept() {
        let manifest = File { path: "/manifest.webmanifest", body: b"{}", gzip: false };
        assert_eq!(manifest.content_type(), "application/manifest+json");
        let worker = File { path: "/sw.js", body: b"js", gzip: true };
        assert_eq!((worker.content_type(), worker.cache()), ("text/javascript; charset=utf-8", Cache::NoStore));
    }

    #[test]
    fn every_head_line_is_a_header() {
        let mut out = String::new();
        write_head(&mut out, &FILES[0], "'self'", true).unwrap();
        let head = out.strip_suffix("\r\n\r\n").unwrap();
        assert!(head.lines().skip(1).all(|l| l.contains(": ")), "{out}");
    }
}
