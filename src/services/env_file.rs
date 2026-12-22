//! Reads and edits a project's `.env`, changing only the lines it has to.

use std::path::{Path, PathBuf};
use std::{fs, io};

pub struct EnvFile {
    path: PathBuf,
    contents: String,
}

impl EnvFile {
    /// `None` when the project has no `.env`.
    pub fn open(project: &Path) -> io::Result<Option<Self>> {
        let path = project.join(".env");
        match fs::read_to_string(&path) {
            Ok(contents) => Ok(Some(Self { path, contents })),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// The value of `key`, without its quotes.
    pub fn get(&self, key: &str) -> Option<&str> {
        let value = self.contents.lines().find_map(|line| assigned(line, key))?;

        // `lines` drops the \r of a CRLF file, which would otherwise make every comparison fail...
        Some(value.trim().trim_matches(['"', '\'']))
    }

    /// Like [`get`](Self::get), but `None` for blank and `null` values and ones that refer to
    /// another variable.
    pub fn literal(&self, key: &str) -> Option<&str> {
        self.get(key).filter(|value| {
            !value.is_empty() && !value.eq_ignore_ascii_case("null") && !value.contains("${")
        })
    }

    /// Writes the values that are missing or different, and returns their keys.
    pub fn set<'a>(&mut self, values: &[(&'a str, String)]) -> io::Result<Vec<&'a str>> {
        let mut changed = Vec::new();
        for (key, value) in values {
            if self.get(key) != Some(value) {
                self.contents = with_value(&self.contents, key, value);
                changed.push(*key);
            }
        }
        if !changed.is_empty() {
            fs::write(&self.path, &self.contents)?;
        }

        Ok(changed)
    }
}

fn assigned<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    line.strip_prefix(key)?.strip_prefix('=')
}

/// `contents` with `key` replaced in place, or appended, keeping the file's own line endings.
fn with_value(contents: &str, key: &str, value: &str) -> String {
    let ending = if contents.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    let mut replaced = false;
    let mut result = String::with_capacity(contents.len() + key.len() + value.len() + 3);
    for line in contents.split_inclusive('\n') {
        if !replaced && assigned(line, key).is_some() {
            replaced = true;
            result.push_str(&format!("{key}={value}"));
            result.push_str(&line[line.trim_end_matches(['\r', '\n']).len()..]);
        } else {
            result.push_str(line);
        }
    }
    if !replaced {
        result.truncate(result.trim_end_matches(['\r', '\n']).len());
        if !result.is_empty() {
            result.push_str(ending);
        }
        result.push_str(&format!("{key}={value}{ending}"));
    }

    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(contents: &str) -> (tempfile::TempDir, EnvFile) {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(".env"), contents).unwrap();
        let env = EnvFile::open(dir.path()).unwrap().unwrap();
        (dir, env)
    }

    fn on_disk(dir: &tempfile::TempDir) -> String {
        fs::read_to_string(dir.path().join(".env")).unwrap()
    }

    #[test]
    fn a_missing_file_is_none() {
        let dir = tempfile::tempdir().unwrap();

        assert!(EnvFile::open(dir.path()).unwrap().is_none());
    }

    #[test]
    fn values_lose_their_quotes() {
        let (_dir, env) = file("A=\"one two\"\nB='x'\nMAIL_HOST_NAME=no\nC=null\nD=${A}\n");

        assert_eq!(env.get("A"), Some("one two"));
        assert_eq!(env.get("B"), Some("x"));
        assert_eq!(env.get("MAIL_HOST"), None);
        assert_eq!((env.literal("C"), env.literal("D")), (None, None));
    }

    #[test]
    fn only_wrong_or_missing_keys_are_written() {
        let (dir, mut env) = file("APP=1\nMAIL_MAILER=log\nMAIL_HOST=127.0.0.1\n");

        let changed = env
            .set(&[
                ("MAIL_MAILER", "smtp".into()),
                ("MAIL_HOST", "127.0.0.1".into()),
                ("MAIL_PORT", "1025".into()),
            ])
            .unwrap();

        assert_eq!(changed, ["MAIL_MAILER", "MAIL_PORT"]);
        assert_eq!(
            on_disk(&dir),
            "APP=1\nMAIL_MAILER=smtp\nMAIL_HOST=127.0.0.1\nMAIL_PORT=1025\n"
        );
    }

    #[test]
    fn crlf_files_stay_crlf_and_compare_equal() {
        let (dir, mut env) = file("MAIL_MAILER=smtp\r\nX=1\r\n");

        assert!(
            env.set(&[("MAIL_MAILER", "smtp".into())])
                .unwrap()
                .is_empty()
        );
        env.set(&[("X", "2".into()), ("Y", "$3\\".into())]).unwrap();

        assert_eq!(on_disk(&dir), "MAIL_MAILER=smtp\r\nX=2\r\nY=$3\\\r\n");
    }
}
