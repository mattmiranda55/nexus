//! Links that open a file at a line in the user's editor.

use std::path::Path;

use crate::models::Editor;

impl Editor {
    pub const ALL: [Self; 9] = [
        Self::Vscode,
        Self::Vscodium,
        Self::Cursor,
        Self::Zed,
        Self::Phpstorm,
        Self::Rustrover,
        Self::Goland,
        Self::Sublime,
        Self::Textmate,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Vscode => "VS Code",
            Self::Vscodium => "VSCodium",
            Self::Cursor => "Cursor",
            Self::Zed => "Zed",
            Self::Phpstorm => "PhpStorm",
            Self::Rustrover => "RustRover",
            Self::Goland => "GoLand",
            Self::Sublime => "Sublime Text",
            Self::Textmate => "TextMate",
        }
    }

    pub fn url(self, file: &Path, line: u32) -> String {
        let path = url_path(&file.to_string_lossy());
        match self {
            Self::Vscode => format!("vscode://file{path}:{line}"),
            Self::Vscodium => format!("vscodium://file{path}:{line}"),
            Self::Cursor => format!("cursor://file{path}:{line}"),
            Self::Zed => format!("zed://file{path}:{line}"),
            Self::Phpstorm => format!("phpstorm://open?file={path}&line={line}"),
            Self::Rustrover => format!("rustrover://open?file={path}&line={line}"),
            Self::Goland => format!("goland://open?file={path}&line={line}"),
            Self::Sublime => format!("subl://open?url=file://{path}&line={line}"),
            Self::Textmate => format!("txmt://open?url=file://{path}&line={line}"),
        }
    }
}

/// The path with forward slashes, a leading one even before a Windows drive, and everything else
/// a URL gives a meaning to escaped.
fn url_path(path: &str) -> String {
    let path = path
        .strip_prefix(r"\\?\")
        .unwrap_or(path)
        .replace('\\', "/");
    let drive = path.as_bytes().get(1) == Some(&b':') && path.as_bytes()[0].is_ascii_alphabetic();
    let mut url = String::from(if path.starts_with('/') { "" } else { "/" });
    for (index, byte) in path.bytes().enumerate() {
        let plain = byte.is_ascii_alphanumeric()
            || matches!(byte, b'/' | b'-' | b'_' | b'.' | b'~')
            || (drive && index == 1);
        if plain {
            url.push(byte as char);
        } else {
            url.push_str(&format!("%{byte:02X}"));
        }
    }

    url
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_editor_has_its_own_scheme() {
        let file = Path::new("/app/a b/Foo.php");

        assert_eq!(
            Editor::Vscode.url(file, 7),
            "vscode://file/app/a%20b/Foo.php:7"
        );
        assert_eq!(
            Editor::Phpstorm.url(file, 7),
            "phpstorm://open?file=/app/a%20b/Foo.php&line=7"
        );
        assert_eq!(
            Editor::Sublime.url(file, 7),
            "subl://open?url=file:///app/a%20b/Foo.php&line=7"
        );
    }

    #[test]
    fn windows_paths_become_urls() {
        assert_eq!(url_path(r"C:\Users\me\a#b.php"), "/C:/Users/me/a%23b.php");
        assert_eq!(url_path(r"\\?\C:\x.rs"), "/C:/x.rs");
    }

    #[test]
    fn a_path_cannot_add_parameters() {
        assert_eq!(url_path("/a&line=9?x"), "/a%26line%3D9%3Fx");
    }
}
