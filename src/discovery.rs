//! Directory discovery with `.gitignore` rules, independent of the git executable.

use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader};
use std::path::Path;

use ignore::Match;
use ignore::gitignore::{Gitignore, GitignoreBuilder};
use walkdir::WalkDir;

const EXCLUDED_DIRS: &[&str] = &[
    ".git",
    ".hg",
    ".svn",
    ".venv",
    ".nox",
    ".tox",
    "__pycache__",
    ".mypy_cache",
    ".pytest_cache",
    ".ruff_cache",
];

type Discovery = (OsString, Option<String>);

pub(super) fn discover(root: &Path, respect_gitignore: bool) -> Vec<Discovery> {
    let failure = match fs::symlink_metadata(root) {
        Ok(metadata) if metadata.is_dir() => None,
        Ok(metadata) if metadata.is_symlink() => Some("cannot scan a symlink".into()),
        Ok(_) => Some("expected a directory".into()),
        Err(error) => Some(error.to_string()),
    };
    if let Some(message) = failure {
        return vec![(root.as_os_str().to_owned(), Some(message))];
    }

    let mut results = Vec::new();
    // Ancestor matchers apply at depth 0; a visited directory's own matcher
    // first applies at its children's depth. Keep only the active branch.
    let mut rules = Vec::new();
    let match_root = respect_gitignore.then(|| match root.canonicalize() {
        Ok(absolute) => {
            let ancestors: Vec<_> = absolute.ancestors().skip(1).collect();
            for dir in ancestors.into_iter().rev() {
                if let Some(matcher) = load_rules(dir, dir, &mut results) {
                    rules.push((0, matcher));
                }
            }
            absolute
        }
        Err(error) => {
            report_error(&mut results, root, error.to_string());
            root.to_path_buf()
        }
    });

    // A sorted WalkDir enumerates a directory before yielding it, which
    // would read ignored directories before we can prune them. Sort only
    // the discovered files and diagnostics after the walk instead.
    let mut walk = WalkDir::new(root).follow_root_links(false).into_iter();
    while let Some(result) = walk.next() {
        let entry = match result {
            Ok(entry) => entry,
            Err(error) => {
                let message = error
                    .io_error()
                    .map_or_else(|| error.to_string(), ToString::to_string);
                report_error(&mut results, error.path().unwrap_or(root), message);
                continue;
            }
        };
        let path = entry.path();
        let depth = entry.depth();
        let kind = entry.file_type();
        // Filters apply to the explicitly selected directory's contents only.
        if depth > 0 && kind.is_dir() && EXCLUDED_DIRS.iter().any(|name| entry.file_name() == *name)
        {
            walk.skip_current_dir();
            continue;
        }
        if let Some(match_root) = &match_root {
            let match_path = match_root.join(path.strip_prefix(root).unwrap());
            while rules
                .last()
                .is_some_and(|(first_depth, _)| *first_depth > depth)
            {
                rules.pop();
            }
            let ignored = depth > 0
                && rules
                    .iter()
                    .rev()
                    .find_map(
                        |(_, matcher)| match matcher.matched(&match_path, kind.is_dir()) {
                            Match::None => None,
                            Match::Ignore(_) => Some(true),
                            Match::Whitelist(_) => Some(false),
                        },
                    )
                    .unwrap_or(false);
            if ignored {
                if kind.is_dir() {
                    walk.skip_current_dir();
                }
                continue;
            }
            if kind.is_dir()
                && let Some(matcher) = load_rules(path, &match_path, &mut results)
            {
                rules.push((depth + 1, matcher));
            }
        }
        if kind.is_file() && entry.file_name().as_encoded_bytes().ends_with(b".py") {
            results.push((entry.into_path().into_os_string(), None));
        }
    }
    results.sort_unstable();
    results
}

fn open_rule_file(path: &Path) -> io::Result<Option<File>> {
    if !fs::symlink_metadata(path)?.is_file() {
        return Ok(None);
    }
    let mut options = OpenOptions::new();
    options.read(true);
    // The entry can change between the metadata check and open. Don't follow
    // a replacement symlink or block opening a replacement FIFO on Unix.
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = options.open(path)?;
    Ok(file.metadata()?.is_file().then_some(file))
}

fn load_rules(dir: &Path, match_dir: &Path, results: &mut Vec<Discovery>) -> Option<Gitignore> {
    let path = dir.join(".gitignore");
    let file = match open_rule_file(&path) {
        Ok(Some(file)) => file,
        Ok(None) => return None,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return None,
        Err(error) => {
            report_error(results, &path, error.to_string());
            return None;
        }
    };
    let mut builder = GitignoreBuilder::new(match_dir);
    let mut reader = BufReader::new(file);
    let mut bytes = Vec::new();
    for number in 1.. {
        bytes.clear();
        match reader.read_until(b'\n', &mut bytes) {
            Ok(0) => break,
            Ok(_) => {}
            Err(error) => {
                report_error(results, &path, format!("line {number}: {error}"));
                break;
            }
        }
        let mut line = bytes.as_slice();
        if let Some(without_newline) = line.strip_suffix(b"\n") {
            line = without_newline
                .strip_suffix(b"\r")
                .unwrap_or(without_newline);
        }
        if number == 1 {
            line = line.strip_prefix(b"\xef\xbb\xbf").unwrap_or(line);
        }
        if line.starts_with(b"#") {
            continue;
        }
        let error = match std::str::from_utf8(line) {
            Ok(line) => builder
                .add_line(None, line)
                .err()
                .map(|error| error.to_string()),
            Err(_) => Some("unsupported non-UTF-8 pattern".into()),
        };
        if let Some(error) = error {
            report_error(results, &path, format!("line {number}: {error}"));
        }
    }
    match builder.build() {
        Ok(matcher) => (!matcher.is_empty()).then_some(matcher),
        Err(error) => {
            report_error(results, &path, error.to_string());
            None
        }
    }
}

fn report_error(results: &mut Vec<Discovery>, path: &Path, message: String) {
    // Keep the OS path separate and leave display escaping to the CLI.
    results.push((path.as_os_str().to_owned(), Some(message)));
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    struct Tree(PathBuf);

    impl Tree {
        fn new() -> Self {
            static NEXT_ID: AtomicUsize = AtomicUsize::new(0);
            loop {
                let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
                let path = std::env::temp_dir().join(format!("biopsy-{}-{id}", std::process::id()));
                match fs::create_dir(&path) {
                    Ok(()) => return Self(path),
                    Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
                    Err(err) => panic!("{err}"),
                }
            }
        }

        fn write(&self, path: &str, contents: &str) {
            let path = self.0.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, contents).unwrap();
        }
    }

    impl Drop for Tree {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn assert_files(root: &Path, paths: &[&str]) {
        let expected: Vec<_> = paths
            .iter()
            .map(|path| (root.join(path).into_os_string(), None))
            .collect();
        assert_eq!(discover(root, true), expected);
    }

    #[test]
    fn applies_ordered_nested_and_ancestor_rules_without_a_repository() {
        let tree = Tree::new();
        tree.write(
            ".gitignore",
            "/project/*.py\n!keep.py\nagain.py\n!again.py\nagain.py\n",
        );
        tree.write("project/.gitignore", "!restore.py\nkeep.py\n");
        for name in ["skip", "keep", "again", "restore"] {
            tree.write(&format!("project/{name}.py"), "");
        }
        tree.write("project/nested/visible.py", "");
        assert_files(
            &tree.0.join("project"),
            &["nested/visible.py", "restore.py"],
        );
    }

    #[test]
    fn includes_hidden_files_but_prunes_hard_exclusions_and_other_ignore_sources() {
        let tree = Tree::new();
        tree.write(".gitignore", "!/.venv/\n");
        tree.write(".git/info/exclude", "*.py\n");
        tree.write(".ignore", "*.py\n");
        for directory in EXCLUDED_DIRS {
            tree.write(&format!("{directory}/skip.py"), "");
        }
        for path in ["z.py", "case.PY", ".py", ".hidden/a.py", "file.py/b.py"] {
            tree.write(path, "");
        }
        assert_files(&tree.0, &[".hidden/a.py", ".py", "file.py/b.py", "z.py"]);
    }

    #[cfg(unix)]
    #[test]
    fn does_not_follow_file_directory_or_root_symlinks() {
        use std::os::unix::fs::symlink;

        let tree = Tree::new();
        tree.write("actual/file.py", "");
        let link = tree.0.join("dir-link");
        symlink("actual", &link).unwrap();
        symlink("actual/file.py", tree.0.join("file-link.py")).unwrap();
        assert_files(&tree.0, &["actual/file.py"]);
        assert_eq!(
            discover(&link, true),
            [(link.into_os_string(), Some("cannot scan a symlink".into()))]
        );
    }

    #[cfg(unix)]
    #[test]
    fn does_not_load_symlinked_ancestor_or_nested_gitignores() {
        use std::os::unix::fs::symlink;

        let tree = Tree::new();
        tree.write("rules", "*.py\n");
        tree.write("project/root.py", "");
        tree.write("project/nested/child.py", "");
        symlink("rules", tree.0.join(".gitignore")).unwrap();
        symlink("../../rules", tree.0.join("project/nested/.gitignore")).unwrap();
        assert_files(&tree.0.join("project"), &["nested/child.py", "root.py"]);
    }

    #[cfg(unix)]
    #[test]
    fn does_not_block_on_a_gitignore_fifo() {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;
        use std::sync::mpsc;
        use std::time::Duration;

        let tree = Tree::new();
        tree.write("keep.py", "");
        let path = tree.0.join(".gitignore");
        let path = CString::new(path.as_os_str().as_bytes()).unwrap();
        // SAFETY: path is a valid, NUL-terminated string for the duration of the call.
        assert_eq!(unsafe { libc::mkfifo(path.as_ptr(), 0o600) }, 0);

        let root = tree.0.clone();
        let (send, receive) = mpsc::channel();
        std::thread::spawn(move || send.send(discover(&root, true)).unwrap());
        let results = receive
            .recv_timeout(Duration::from_secs(5))
            .expect("discovery blocked opening a .gitignore FIFO");
        assert_eq!(results, [(tree.0.join("keep.py").into_os_string(), None)]);
    }

    #[test]
    fn non_utf8_comments_do_not_interrupt_rules() {
        let tree = Tree::new();
        fs::write(tree.0.join(".gitignore"), b"*.py\n# caf\xe9\n!keep.py\n").unwrap();
        tree.write("keep.py", "");
        tree.write("skip.py", "");
        assert_files(&tree.0, &["keep.py"]);
    }

    #[test]
    fn non_utf8_patterns_report_a_line_error_without_losing_other_rules() {
        let tree = Tree::new();
        let rules = tree.0.join(".gitignore");
        fs::write(
            &rules,
            b"\xef\xbb\xbf# caf\xe9\r\n*.py\r\ncaf\xe9.py\r\n!keep.py",
        )
        .unwrap();
        tree.write("keep.py", "");
        tree.write("skip.py", "");
        assert_eq!(
            discover(&tree.0, true),
            [
                (
                    rules.into_os_string(),
                    Some("line 3: unsupported non-UTF-8 pattern".into())
                ),
                (tree.0.join("keep.py").into_os_string(), None),
            ]
        );
    }

    #[test]
    fn prunes_ignored_parents_but_accepts_them_as_explicit_roots() {
        let tree = Tree::new();
        tree.write(".gitignore", "/blocked/\n!/blocked/keep.py\n");
        tree.write("blocked/.gitignore", "!keep.py\n");
        tree.write("blocked/keep.py", "");
        tree.write("filtered/.gitignore", "*.py\n");
        tree.write("filtered/skip.py", "");
        tree.write("sibling/keep.py", "");
        assert_files(&tree.0, &["sibling/keep.py"]);
        assert_files(&tree.0.join("blocked"), &["keep.py"]);
    }

    #[test]
    fn reports_ignore_errors_and_keeps_walking() {
        let tree = Tree::new();
        tree.write(".gitignore", "[z-a]\n*.py\n!keep.py\n");
        tree.write("project/.gitignore", "[z-a]\n");
        tree.write("project/skip.py", "");
        tree.write("project/keep.py", "");
        let root = tree.0.join("project");
        let results = discover(&root, true);
        let ancestor = tree.0.canonicalize().unwrap().join(".gitignore");
        assert_eq!(results.len(), 3);
        for ((path, message), expected) in
            results
                .iter()
                .zip([ancestor, root.join(".gitignore"), root.join("keep.py")])
        {
            assert_eq!(path, expected.as_os_str());
            assert_eq!(message.is_some(), expected.ends_with(".gitignore"));
        }
    }
}
