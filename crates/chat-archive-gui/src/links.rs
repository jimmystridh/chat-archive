//! Following links in a Conversation: web links open in the browser, links to
//! local files and folders (often with a `:line` or `#L12` suffix) open in
//! their default app; relative ones are taken from the Conversation's folder.

use std::path::{Path, PathBuf};

use rune::Tx;

use crate::state::App;

/// Extensions macOS runs or installs rather than shows: these are revealed in
/// Finder instead of opened, so a link in a Conversation never runs anything.
const RUNNABLE: &[&str] = &[
    "app",
    "action",
    "applescript",
    "bundle",
    "command",
    "dmg",
    "jar",
    "kext",
    "mpkg",
    "pkg",
    "prefpane",
    "scpt",
    "scptd",
    "sh",
    "terminal",
    "tool",
    "workflow",
];

#[derive(Debug, PartialEq, Eq)]
pub enum LinkTarget {
    Web(String),
    /// A local file or folder that exists.
    Open(PathBuf),
    /// A local file that would run if opened.
    Reveal(PathBuf),
    /// A local path that is no longer there.
    Missing(PathBuf),
    /// Something else, such as an app's own `plugin:` scheme.
    Unsupported,
}

/// Where `link` leads, with relative paths taken from `cwd`.
pub fn resolve(link: &str, cwd: Option<&Path>) -> LinkTarget {
    let link = link.trim();
    if ["http://", "https://", "mailto:"].iter().any(|scheme| {
        link.get(..scheme.len())
            .is_some_and(|s| s.eq_ignore_ascii_case(scheme))
    }) {
        return LinkTarget::Web(link.to_string());
    }
    let Some(path) = local_path(link, cwd) else {
        return LinkTarget::Unsupported;
    };
    let Some(path) = without_position(&path) else {
        return LinkTarget::Missing(path);
    };
    if path.is_file() && is_runnable(&path) {
        LinkTarget::Reveal(path)
    } else {
        LinkTarget::Open(path)
    }
}

fn local_path(link: &str, cwd: Option<&Path>) -> Option<PathBuf> {
    if let Some(rest) = link.strip_prefix("file://") {
        return Some(PathBuf::from(percent_decode(
            rest.strip_prefix("localhost").unwrap_or(rest),
        )));
    }
    if let Some(rest) = link.strip_prefix("~/") {
        return dirs::home_dir().map(|home| home.join(rest));
    }
    if link.starts_with('/') {
        return Some(PathBuf::from(link));
    }
    let has_scheme = link.split_once(':').is_some_and(|(scheme, _)| {
        !scheme.is_empty() && scheme.chars().all(|c| c.is_ascii_alphabetic()) && scheme.len() > 1
    });
    if has_scheme || link.starts_with('#') || link.is_empty() {
        return None;
    }
    cwd.map(|cwd| cwd.join(link))
}

/// `path` as it exists on disk, trying it without a trailing `#L12`,
/// `#L12-L20`, `:12` or `:12:3` position.
fn without_position(path: &Path) -> Option<PathBuf> {
    if path.exists() {
        return Some(path.to_path_buf());
    }
    let text = path.to_str()?;
    let anchorless = text.split_once('#').map_or(text, |(before, _)| before);
    let mut candidate = anchorless;
    for _ in 0..2 {
        if Path::new(candidate).exists() {
            return Some(PathBuf::from(candidate));
        }
        match candidate.rsplit_once(':') {
            Some((before, after))
                if !after.is_empty() && after.chars().all(|c| c.is_ascii_digit() || c == '-') =>
            {
                candidate = before;
            }
            _ => break,
        }
    }
    Path::new(candidate)
        .exists()
        .then(|| PathBuf::from(candidate))
}

fn is_runnable(path: &Path) -> bool {
    let by_extension = path
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            RUNNABLE
                .iter()
                .any(|runnable| ext.eq_ignore_ascii_case(runnable))
        });
    by_extension || is_executable(path)
}

#[cfg(unix)]
fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path).is_ok_and(|meta| meta.permissions().mode() & 0o111 != 0)
}

#[cfg(not(unix))]
fn is_executable(_: &Path) -> bool {
    false
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = bytes
            .get(i + 1..i + 3)
            .and_then(|pair| std::str::from_utf8(pair).ok())
            .and_then(|pair| u8::from_str_radix(pair, 16).ok());
        match (bytes[i], hex) {
            (b'%', Some(byte)) => {
                out.push(byte);
                i += 3;
            }
            (byte, _) => {
                out.push(byte);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

impl App {
    /// Follows a link clicked in the open Conversation.
    pub fn follow_link(&mut self, link: &str, tx: &mut Tx) {
        let cwd = self.open.as_ref().map(|open| open.entry.dir.clone());
        let opened = match resolve(link, cwd.as_deref()) {
            LinkTarget::Web(url) => tx.open_url(&url).map_err(|error| error.to_string()),
            LinkTarget::Open(path) => tx.open_path(&path).map_err(|error| error.to_string()),
            LinkTarget::Reveal(path) => tx.reveal_path(&path).map_err(|error| error.to_string()),
            LinkTarget::Missing(path) => {
                self.toast(
                    "That file is no longer there",
                    Some(path.display().to_string()),
                    true,
                );
                return;
            }
            LinkTarget::Unsupported => Err(format!("{link} isn't a web or file link")),
        };
        if let Err(error) = opened {
            self.toast("Couldn't open the link", Some(error), true);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn web_links_go_to_the_browser() {
        assert_eq!(
            resolve("https://example.com/a?b=1", None),
            LinkTarget::Web("https://example.com/a?b=1".into())
        );
        assert_eq!(
            resolve("mailto:me@example.com", None),
            LinkTarget::Web("mailto:me@example.com".into())
        );
        assert_eq!(
            resolve("plugin://{{plugin_id}}", None),
            LinkTarget::Unsupported
        );
        assert_eq!(resolve("#section", None), LinkTarget::Unsupported);
    }

    #[test]
    fn file_links_open_without_their_position() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("app.py");
        std::fs::write(&file, "print()").unwrap();
        let shown = file.display().to_string();

        for link in [
            shown.clone(),
            format!("{shown}:12"),
            format!("{shown}:12:3"),
            format!("{shown}#L12-L20"),
            format!("file://{}", shown.replace(' ', "%20")),
        ] {
            assert_eq!(
                resolve(&link, None),
                LinkTarget::Open(file.clone()),
                "{link}"
            );
        }
        assert_eq!(
            resolve("app.py:7", Some(dir.path())),
            LinkTarget::Open(file.clone()),
            "relative to the Conversation's folder"
        );
        assert_eq!(
            resolve("app.py", None),
            LinkTarget::Unsupported,
            "no directory"
        );
        assert_eq!(
            resolve(&format!("{shown}.gone:3"), None),
            LinkTarget::Missing(PathBuf::from(format!("{shown}.gone:3")))
        );
        assert_eq!(
            resolve(&dir.path().display().to_string(), None),
            LinkTarget::Open(dir.path().to_path_buf()),
            "folders open in Finder"
        );
    }

    #[test]
    fn runnable_files_are_revealed_instead_of_opened() {
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("deploy.command");
        std::fs::write(&script, "echo hi").unwrap();
        assert_eq!(
            resolve(&script.display().to_string(), None),
            LinkTarget::Reveal(script)
        );

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let binary = dir.path().join("tool");
            std::fs::write(&binary, "").unwrap();
            std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o755)).unwrap();
            assert_eq!(
                resolve(&binary.display().to_string(), None),
                LinkTarget::Reveal(binary)
            );
        }
    }

    #[test]
    fn clicking_a_link_in_a_conversation_opens_it() {
        let mut rt = rune::App::new(crate::spec(|| crate::demo_app(false)))
            .headless_runtime((1280.0, 820.0), rune::Env::new(true, 1.0));
        rt.update(|s, tx| s.follow_link("https://example.com/docs", tx));
        assert_eq!(rt.take_url_requests(), ["https://example.com/docs"]);

        let file = tempfile::NamedTempFile::new().unwrap();
        let link = format!("{}:4", file.path().display());
        rt.update(move |s, tx| s.follow_link(&link, tx));
        let paths: Vec<PathBuf> = rt
            .take_path_requests()
            .into_iter()
            .map(|r| r.path)
            .collect();
        assert_eq!(paths, [file.path().to_path_buf()]);

        rt.update(|s, tx| s.follow_link("/no/such/file.rs:3", tx));
        let toast = rt.state.toasts.last().expect("says why nothing opened");
        assert!(toast.failed);
        assert_eq!(toast.title, "That file is no longer there");
    }
}
