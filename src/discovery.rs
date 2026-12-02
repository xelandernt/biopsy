//! Directory discovery with `.gitignore` rules, independent of the git executable.

use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, Read};
use std::path::{Path, PathBuf};

use gix_glob::wildmatch;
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
    // first applies at its children's depth. A None frame marks a repository
    // boundary, so outer rules are hidden until we return to a sibling.
    let mut rules: Vec<(usize, Option<Rules>)> = Vec::new();
    let match_root = respect_gitignore.then(|| match root.canonicalize() {
        Ok(absolute) => {
            let mut ancestors = Vec::new();
            for dir in absolute.ancestors() {
                if dir != absolute {
                    ancestors.push(dir);
                }
                if is_git_root(dir) {
                    break;
                }
            }
            for dir in ancestors.into_iter().rev() {
                if let Some(matcher) = load_rules(dir, dir, &mut results) {
                    rules.push((0, Some(matcher)));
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
                    .map_while(|(_, matcher)| matcher.as_ref())
                    .find_map(|matcher| matcher.matched(&match_path, kind.is_dir()))
                    .unwrap_or(false);
            if ignored {
                if kind.is_dir() {
                    walk.skip_current_dir();
                }
                continue;
            }
            if kind.is_dir() {
                if depth > 0 && is_git_root(path) {
                    rules.push((depth + 1, None));
                }
                if let Some(matcher) = load_rules(path, &match_path, &mut results) {
                    rules.push((depth + 1, Some(matcher)));
                }
            }
        }
        if kind.is_file() && entry.file_name().as_encoded_bytes().ends_with(b".py") {
            results.push((entry.into_path().into_os_string(), None));
        }
    }
    results.sort_unstable();
    results
}

fn is_git_root(dir: &Path) -> bool {
    let marker = dir.join(".git");
    if marker.is_dir() {
        return is_git_directory(&marker);
    }
    // Worktrees and submodules use a pointer relative to the worktree root.
    // Read only a regular file, with a bound on the amount of metadata read.
    let Ok(Some(file)) = open_regular_file(&marker) else {
        return false;
    };
    let mut bytes = Vec::new();
    const MAX_GITFILE_BYTES: u64 = 8192;
    if file
        .take(MAX_GITFILE_BYTES + 1)
        .read_to_end(&mut bytes)
        .is_err()
        || bytes.len() as u64 > MAX_GITFILE_BYTES
    {
        return false;
    }
    let end = bytes
        .iter()
        .rposition(|&byte| !matches!(byte, b'\r' | b'\n'));
    let Some(pointer) = end.and_then(|end| bytes[..=end].strip_prefix(b"gitdir: ")) else {
        return false;
    };
    #[cfg(unix)]
    let path = {
        use std::os::unix::ffi::OsStrExt;
        Path::new(std::ffi::OsStr::from_bytes(pointer))
    };
    #[cfg(not(unix))]
    let path = match std::str::from_utf8(pointer) {
        Ok(pointer) => Path::new(pointer),
        Err(_) => return false,
    };
    !pointer.is_empty() && is_git_directory(&dir.join(path))
}

fn is_git_directory(path: &Path) -> bool {
    // A linked worktree's objects and refs live in the common directory.
    path.join("HEAD").is_file()
        && ((path.join("objects").is_dir() && path.join("refs").is_dir())
            || path.join("commondir").is_file())
}

fn open_regular_file(path: &Path) -> io::Result<Option<File>> {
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

fn load_rules(dir: &Path, match_dir: &Path, results: &mut Vec<Discovery>) -> Option<Rules> {
    let path = dir.join(".gitignore");
    let file = match open_regular_file(&path) {
        Ok(Some(file)) => file,
        Ok(None) => return None,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return None,
        Err(error) => {
            report_error(results, &path, error.to_string());
            return None;
        }
    };
    let mut patterns = Vec::new();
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
        let line = bytes.strip_suffix(b"\n").unwrap_or(&bytes);
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        let line = if number == 1 {
            line.strip_prefix(b"\xef\xbb\xbf").unwrap_or(line)
        } else {
            line
        };
        if let Some(mut pattern) = IgnorePattern::parse(line) {
            match pattern.prepare() {
                Ok(warning) => {
                    if let Some(warning) = warning {
                        report_error(results, &path, format!("line {number}: {warning}"));
                    }
                    patterns.push(pattern);
                }
                Err(error) => report_error(results, &path, format!("line {number}: {error}")),
            }
        }
    }
    (!patterns.is_empty()).then(|| Rules {
        base: match_dir.to_path_buf(),
        patterns,
    })
}

struct Rules {
    base: PathBuf,
    patterns: Vec<IgnorePattern>,
}

impl Rules {
    // None means no decision; the previous matcher on the stack still applies.
    fn matched(&self, path: &Path, is_dir: bool) -> Option<bool> {
        let relative = path.strip_prefix(&self.base).ok()?;
        let basename = relative.file_name()?.as_encoded_bytes();
        let mut slash_path = None;
        self.patterns.iter().rev().find_map(|pattern| {
            if pattern.directory_only && !is_dir {
                return None;
            }
            let candidate = if pattern.anchored {
                slash_path.get_or_insert_with(|| {
                    // Git uses '/' regardless of platform, without treating a
                    // literal backslash in a Unix filename as a separator.
                    let mut bytes = Vec::new();
                    for component in relative.components() {
                        if !bytes.is_empty() {
                            bytes.push(b'/');
                        }
                        bytes.extend_from_slice(component.as_os_str().as_encoded_bytes());
                    }
                    bytes
                })
            } else {
                basename
            };
            pattern.matches(candidate).then_some(!pattern.negated)
        })
    }
}

struct IgnorePattern {
    text: Vec<u8>,
    literal_prefix_len: usize,
    anchored: bool,
    directory_only: bool,
    negated: bool,
}

impl IgnorePattern {
    fn parse(line: &[u8]) -> Option<Self> {
        // Git parses each line as a C string; the next line is still read.
        let line = line.split(|&byte| byte == 0).next().unwrap();
        if line.starts_with(b"#") {
            return None;
        }
        // Git removes only unescaped ASCII spaces at the end of the line.
        let mut bytes = line.iter().enumerate();
        let mut trailing_spaces = line.len();
        while let Some((index, byte)) = bytes.next() {
            if *byte == b' ' {
                trailing_spaces = trailing_spaces.min(index);
            } else {
                if *byte == b'\\' {
                    bytes.next();
                }
                trailing_spaces = line.len();
            }
        }
        let text = &line[..trailing_spaces];
        let negated = text.starts_with(b"!");
        let text = text.strip_prefix(b"!").unwrap_or(text);
        let directory_only = text.ends_with(b"/");
        let text = text.strip_suffix(b"/").unwrap_or(text);
        let anchored = text.contains(&b'/');
        let text = text.strip_prefix(b"/").unwrap_or(text);
        (!text.is_empty()).then(|| Self {
            text: text.to_vec(),
            literal_prefix_len: text
                .iter()
                .position(|byte| b"*?[\\".contains(byte))
                .unwrap_or(text.len()),
            anchored,
            directory_only,
            negated,
        })
    }

    fn matches(&self, candidate: &[u8]) -> bool {
        if self.literal_prefix_len == self.text.len() {
            return candidate == self.text;
        }
        candidate.starts_with(&self.text[..self.literal_prefix_len])
            && wildmatch(
                self.text.as_slice().into(),
                candidate.into(),
                wildmatch::Mode::NO_MATCH_SLASH_LITERAL,
            )
    }

    // Check syntax and work around gix-glob limitations before matching.
    fn prepare(&mut self) -> Result<Option<&'static str>, &'static str> {
        let mut bytes = self.text.iter();
        let mut literal_brackets = Vec::new();
        let mut recursive_stars = 0;
        let mut warning = None;
        while let Some(byte) = bytes.next() {
            match byte {
                b'\\' => {
                    bytes.next().ok_or("trailing escape")?;
                }
                b'[' if validate_class(&mut bytes, self.text.len(), &mut literal_brackets)? => {
                    // Git still matches the first endpoint as a literal.
                    warning = Some("reversed range in character class");
                }
                b'*' => {
                    let single = bytes.as_slice().first() != Some(&b'*');
                    while bytes.as_slice().first() == Some(&b'*') {
                        bytes.next();
                    }
                    // A star run can recurse once along any given branch,
                    // except at the end or for the non-recursive `*/` case.
                    if bytes
                        .as_slice()
                        .first()
                        .is_some_and(|&next| !single || next != b'/')
                    {
                        recursive_stars += 1;
                    }
                }
                _ => {}
            }
        }
        // gix-glob 0.30 can turn reaching depth 64 into a silent non-match.
        if recursive_stars >= 64 {
            return Err("pattern may exceed wildmatch's recursion limit; rule skipped");
        }
        if !literal_brackets.is_empty() {
            let mut normalized = Vec::with_capacity(self.text.len() + literal_brackets.len());
            let mut start = 0;
            for index in literal_brackets {
                normalized.extend_from_slice(&self.text[start..index]);
                normalized.push(b'\\');
                start = index;
            }
            normalized.extend_from_slice(&self.text[start..]);
            // All insertions are inside classes, after the literal prefix.
            self.text = normalized;
        }
        Ok(warning)
    }
}

fn validate_class(
    bytes: &mut std::slice::Iter<'_, u8>,
    text_len: usize,
    literal_brackets: &mut Vec<usize>,
) -> Result<bool, &'static str> {
    let mut reversed = false;
    let mut previous = None;
    let mut byte = bytes.next().copied();
    if matches!(byte, Some(b'!' | b'^')) {
        byte = bytes.next().copied();
    }
    // A ']' in the first position is literal, even after a negation.
    loop {
        let current = byte.ok_or("unclosed character class")?;
        previous = match current {
            b'\\' => Some(*bytes.next().ok_or("trailing escape in character class")?),
            b'-' if previous.is_some() && !matches!(bytes.clone().next(), None | Some(b']')) => {
                let mut end = *bytes.next().unwrap();
                if end == b'\\' {
                    end = *bytes.next().ok_or("trailing escape in character class")?;
                }
                reversed |= previous.is_some_and(|start| start > end);
                None
            }
            b'[' if bytes.as_slice().first() == Some(&b':') => {
                // Git only recognizes a POSIX class when it ends in ':]';
                // otherwise '[' and ':' are ordinary class members.
                let tail = bytes.as_slice();
                let end = tail
                    .iter()
                    .position(|&b| b == b']')
                    .ok_or("unclosed character class")?;
                if let Some(name) = tail[1..end].strip_suffix(b":") {
                    if !matches!(
                        name,
                        b"alnum"
                            | b"alpha"
                            | b"blank"
                            | b"cntrl"
                            | b"digit"
                            | b"graph"
                            | b"lower"
                            | b"print"
                            | b"punct"
                            | b"space"
                            | b"upper"
                            | b"xdigit"
                    ) {
                        return Err("unknown POSIX character class");
                    }
                    bytes.nth(end);
                    None
                } else {
                    // Escape the literal opening bracket to prevent gix-glob
                    // from taking its broken POSIX-class fallback branch.
                    literal_brackets.push(text_len - tail.len() - 1);
                    Some(current)
                }
            }
            _ => Some(current),
        };
        byte = bytes.next().copied();
        if byte == Some(b']') {
            return Ok(reversed);
        }
    }
}

fn report_error(results: &mut Vec<Discovery>, path: &Path, message: String) {
    // Keep the OS path separate and leave display escaping to the CLI.
    results.push((path.as_os_str().to_owned(), Some(message)));
}

#[cfg(test)]
mod tests {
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
        let actual = discover(root, true);
        assert_eq!(actual.len(), paths.len(), "{actual:?}");
        for ((path, message), expected) in actual.iter().zip(paths) {
            assert_eq!(Path::new(path), root.join(expected));
            assert_eq!(message, &None);
        }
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
        let results = discover(&link, true);
        let [(path, message)] = results.as_slice() else {
            panic!("{results:?}")
        };
        assert_eq!(Path::new(path), link);
        assert_eq!(message.as_deref(), Some("cannot scan a symlink"));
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
        let [(path, message)] = results.as_slice() else {
            panic!("{results:?}")
        };
        assert_eq!(Path::new(path), tree.0.join("keep.py"));
        assert_eq!(message, &None);
    }

    #[test]
    fn non_utf8_comments_do_not_interrupt_rules() {
        let tree = Tree::new();
        fs::write(tree.0.join(".gitignore"), b"*.py\n# caf\xe9\n!keep.py\n").unwrap();
        tree.write("keep.py", "");
        tree.write("skip.py", "");
        assert_files(&tree.0, &["keep.py"]);
    }

    #[cfg(unix)]
    #[test]
    fn matches_non_utf8_names_without_lossy_conversion() {
        use std::os::unix::ffi::OsStrExt;

        let tree = Tree::new();
        fs::write(
            tree.0.join(".gitignore"),
            b"\xef\xbb\xbfcaf\xe9.py\r\nquoted\\\\name.py",
        )
        .unwrap();
        let raw_name = std::ffi::OsStr::from_bytes(b"caf\xe9.py");
        // Some Unix filesystems reject non-UTF-8 filenames. Exercise byte
        // conversion and matching without relying on the filesystem for this name.
        let rules = load_rules(&tree.0, &tree.0, &mut Vec::new()).unwrap();
        assert_eq!(rules.matched(&tree.0.join(raw_name), false), Some(true));
        tree.write("quoted\\name.py", "");
        tree.write("caf\u{fffd}.py", "");
        assert_files(&tree.0, &["caf\u{fffd}.py"]);
    }

    // Cases and expectations from Git's `check-ignore --no-index`.
    type MatchCase = (
        &'static [u8],
        &'static [&'static [u8]],
        &'static [&'static [u8]],
    );
    const GIT_CASES: &[MatchCase] = &[
        (
            b"{a,b}.py",
            &[b"{a,b}.py", b"sub/{a,b}.py"],
            &[b"a.py", b"b.py"],
        ),
        (b"a[/-0]b.py", &[b"a0b.py"], &[b"a/b.py", b"sub/a0b.py"]),
        (b"a[!z]b.py", &[b"axb.py"], &[b"a/b.py", b"azb.py"]),
        (b"r/a[!z]b.py", &[b"r/axb.py"], &[b"r/a/b.py", b"r/azb.py"]),
        (
            b"[[:digit:]].py",
            &[b"8.py"],
            &[b"x.py", b"88.py", "٧.py".as_bytes()],
        ),
        (
            b"[[:upper:]][[:xdigit:]].py",
            &[b"Gf.py"],
            &[b"gf.py", b"Gg.py"],
        ),
        (
            b"[[:x]*.py",
            &[b"x.py", b"sub/x.py", b"[:.py", b"sub/:word.py"],
            &[b"z.py", b"a/xa/other.py"],
        ),
        (
            b"*/[[:x].py",
            &[b"a/x.py", b"a/[.py", b"a/:.py"],
            &[b"x.py", b"a/z.py", b"a/b/x.py"],
        ),
        (
            b"prefix[![:digit:][:x].py",
            &[b"prefixa.py"],
            &[b"prefixx.py", b"prefix:.py", b"prefix[.py", b"prefix8.py"],
        ),
        (b"x.py\0extra", &[b"x.py", b"sub/x.py"], &[b"extra.py"]),
        (
            b"x/***/y.py",
            &[b"x/y.py", b"x/a/y.py", b"x/a/b/y.py"],
            &[b"other/x/y.py"],
        ),
        (b"x/a***b.py", &[b"x/ab.py", b"x/axxb.py"], &[b"x/a/b.py"]),
        (
            b"**/***/*.py",
            &[b"a.py", b"x/a.py", b"x/y/a.py"],
            &[b"a.PY"],
        ),
        (
            br"root/**\/file.py",
            &[b"root/a/file.py", b"root/a/b/file.py"],
            &[b"root/file.py"],
        ),
        (b"tab.py\t", &[b"tab.py\t"], &[b"tab.py"]),
        (b"nbsp.py\xc2\xa0", &[b"nbsp.py\xc2\xa0"], &[b"nbsp.py"]),
        (b"joined\\ .py  ", &[b"joined .py"], &[b"joined.py"]),
        (
            b"trailing.py\\   ",
            &[b"trailing.py "],
            &[b"trailing.py", b"trailing.py  "],
        ),
        (b"\t", &[b"\t"], &[b"s"]),
        (b"caf\xe9.py", &[b"caf\xe9.py"], &["café.py".as_bytes()]),
        (b"?.py", &[b"e.py", b"\xe9.py"], &["é.py".as_bytes()]),
        (b"[z-a].py", &[b"z.py"], &[b"a.py"]),
        (br"\#literal.py", &[b"#literal.py"], &[b"literal.py"]),
        (br"\!literal.py", &[b"!literal.py"], &[b"literal.py"]),
    ];

    #[test]
    fn matches_git_wildmatch_cases_without_git() {
        for &(line, matches, misses) in GIT_CASES {
            let mut pattern = IgnorePattern::parse(line).unwrap();
            assert!(pattern.prepare().is_ok(), "pattern {line:?}");
            for (paths, expected) in [(matches, true), (misses, false)] {
                for path in paths {
                    let candidate = if pattern.anchored {
                        path
                    } else {
                        path.rsplit(|&byte| byte == b'/').next().unwrap()
                    };
                    assert_eq!(
                        pattern.matches(candidate),
                        expected,
                        "pattern {line:?}, path {path:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn truncates_at_nul_without_skipping_later_rules() {
        let tree = Tree::new();
        tree.write(".gitignore", "x.py\0extra\nnext.py\n");
        tree.write("x.py", "");
        tree.write("next.py", "");
        tree.write("extra.py", "");
        assert_files(&tree.0, &["extra.py"]);
    }

    fn many_stars(count: usize) -> (String, String) {
        (
            format!("{}.py", "*a".repeat(count)),
            format!("{}.py", "a".repeat(count)),
        )
    }

    #[test]
    fn reports_rules_that_could_hit_the_recursion_limit() {
        let tree = Tree::new();
        let (supported_pattern, supported_path) = many_stars(63);
        let (limited_pattern, limited_path) = many_stars(64);
        // Anchor the supported rule in a subdirectory so it cannot hide
        // the 64-star case at the root.
        tree.write(
            ".gitignore",
            &format!("{limited_pattern}\nok/{supported_pattern}\n"),
        );
        tree.write(&limited_path, "");
        tree.write(&format!("ok/{supported_path}"), "");
        let results = discover(&tree.0, true);
        assert_eq!(results.len(), 2, "{results:?}");
        assert!(results.contains(&(
            tree.0.join(".gitignore").into_os_string(),
            Some("line 1: pattern may exceed wildmatch's recursion limit; rule skipped".into()),
        )));
        assert!(results.contains(&(tree.0.join(limited_path).into_os_string(), None)));
    }

    #[cfg(unix)]
    #[test]
    #[ignore = "optional comparison with an installed Git"]
    fn git_check_ignore_oracle() {
        use std::io::Write;
        use std::process::{Command, Stdio};

        let tree = Tree::new();
        let git = || {
            let mut command = Command::new("git");
            command
                .current_dir(&tree.0)
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .args([
                    "-c",
                    "core.ignoreCase=false",
                    "-c",
                    "core.excludesFile=/dev/null",
                ]);
            command
        };
        assert!(
            git()
                .args(["init", "-q", "--template="])
                .status()
                .unwrap()
                .success()
        );
        // Git matches this rule even though we cannot apply it reliably.
        let (long_pattern, long_path) = many_stars(64);
        let long_matches = [long_path.as_bytes()];
        let long_misses: [&[u8]; 1] = [b"a.py"];
        let cases = GIT_CASES.iter().copied().chain(std::iter::once((
            long_pattern.as_bytes(),
            long_matches.as_slice(),
            long_misses.as_slice(),
        )));
        for (line, matches, misses) in cases {
            fs::write(tree.0.join(".gitignore"), [line, b"\n"].concat()).unwrap();
            let mut child = git()
                .args(["check-ignore", "--no-index", "-z", "--stdin"])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            {
                let mut stdin = child.stdin.take().unwrap();
                for path in matches.iter().chain(misses) {
                    stdin.write_all(path).unwrap();
                    stdin.write_all(b"\0").unwrap();
                }
            }
            let output = child.wait_with_output().unwrap();
            assert!(output.status.success(), "pattern {line:?}");
            let expected: Vec<_> = matches
                .iter()
                .flat_map(|path| path.iter().copied().chain([0]))
                .collect();
            assert_eq!(output.stdout, expected, "pattern {line:?}");
        }
    }

    #[test]
    fn normalizes_path_components_for_anchored_and_nested_rules() {
        let tree = Tree::new();
        tree.write(
            ".gitignore",
            "/root.py\nsub/***/drop.py\n*.py\t\n*.py\u{a0}\ninside\\ space.py\nclosed.py/\n",
        );
        tree.write("sub/.gitignore", "!keep.py\n/only-here.py\n");
        for path in [
            "root.py",
            "inside space.py",
            "closed.py/hidden.py",
            "root-keep.py",
            "sub/root.py",
            "sub/closed.py",
            "sub/drop.py",
            "sub/deep/drop.py",
            "sub/keep.py",
            "sub/only-here.py",
            "sub/deep/only-here.py",
        ] {
            tree.write(path, "");
        }
        assert_files(
            &tree.0,
            &[
                "root-keep.py",
                "sub/closed.py",
                "sub/deep/only-here.py",
                "sub/keep.py",
                "sub/root.py",
            ],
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
        tree.write("project/.gitignore", "[broken\n[[:bogus:]]\ntrailing\\\n");
        tree.write("project/skip.py", "");
        tree.write("project/keep.py", "");
        let root = tree.0.join("project");
        let results = discover(&root, true);
        let ancestor = tree.0.canonicalize().unwrap().join(".gitignore");
        let mut actual: Vec<_> = results
            .iter()
            .map(|(path, message)| (Path::new(path), message.as_deref()))
            .collect();
        let child = root.join(".gitignore");
        let kept = root.join("keep.py");
        let mut expected = [
            (
                ancestor.as_path(),
                Some("line 1: reversed range in character class"),
            ),
            (child.as_path(), Some("line 1: unclosed character class")),
            (
                child.as_path(),
                Some("line 2: unknown POSIX character class"),
            ),
            (child.as_path(), Some("line 3: trailing escape")),
            (kept.as_path(), None),
        ];
        actual.sort_unstable();
        expected.sort_unstable();
        assert_eq!(actual, expected);
    }
}
