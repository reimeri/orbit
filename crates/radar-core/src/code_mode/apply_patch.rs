use anyhow::{Context, Result, bail, ensure};
use std::{
    fs,
    io::{Read, Write},
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};
use tokio_util::sync::CancellationToken;

enum Edit {
    Add(String),
    Delete,
    Update {
        contents: String,
        destination: Option<PathBuf>,
    },
}

pub(super) fn apply(cwd: &Path, patch: &str, cancel: &CancellationToken) -> Result<String> {
    let lines: Vec<_> = patch.trim().lines().collect();
    let ["*** Begin Patch", body @ .., "*** End Patch"] = lines.as_slice() else {
        bail!("Expected *** Begin Patch and *** End Patch around the edits");
    };
    static PATCHES: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _guard = PATCHES.lock().expect("patch lock");
    let mut body = body;
    let mut edits = Vec::new();
    let mut paths = std::collections::HashSet::new();
    while let Some((&header, mut rest)) = body.split_first() {
        ensure!(!cancel.is_cancelled(), "Patch cancelled before writing");
        let (operation, name) = header
            .split_once(": ")
            .context("Expected a file operation and path")?;
        ensure!(!name.trim().is_empty(), "Missing file path");
        let mut path = cwd.join(name.trim());
        let mut destination = None;
        if let Some((line, remaining)) = rest.split_first()
            && let Some(target) = line.strip_prefix("*** Move to: ")
        {
            ensure!(
                operation == "*** Update File",
                "Only updates can move files"
            );
            ensure!(!target.trim().is_empty(), "Missing move destination");
            let target = cwd.join(target.trim());
            ensure!(
                paths.insert(target.clone()),
                "Duplicate path {}",
                target.display()
            );
            destination = Some(target);
            rest = remaining;
        }
        let end = rest
            .iter()
            .position(|line| line.starts_with("*** ") && *line != "*** End of File")
            .unwrap_or(rest.len());
        let changes;
        (changes, body) = rest.split_at(end);
        let edit = match operation {
            "*** Add File" => {
                let mut contents = String::new();
                for line in changes {
                    contents.push_str(
                        line.strip_prefix('+')
                            .with_context(|| format!("Expected + line in {name}: {line}"))?,
                    );
                    contents.push('\n');
                }
                Edit::Add(contents)
            }
            "*** Delete File" => {
                ensure!(
                    changes.is_empty(),
                    "Unexpected lines after deletion of {name}"
                );
                ensure!(
                    !fs::symlink_metadata(&path)
                        .with_context(|| format!("Cannot delete {name}"))?
                        .is_dir(),
                    "Cannot delete directory {name}"
                );
                Edit::Delete
            }
            "*** Update File" => {
                let mut source = String::new();
                crate::open_regular(&path)
                    .and_then(|mut file| file.read_to_string(&mut source))
                    .with_context(|| format!("Cannot read {name} for update"))?;
                let contents = if changes.is_empty() && destination.is_some() {
                    source
                } else {
                    update(&source, changes).with_context(|| format!("Cannot update {name}"))?
                };
                Edit::Update {
                    contents,
                    destination,
                }
            }
            _ => bail!("Unknown patch operation: {header}"),
        };
        let new_path = match &edit {
            Edit::Add(_) => Some(&path),
            Edit::Update { destination, .. } => destination.as_ref(),
            Edit::Delete => None,
        };
        if let Some(target) = new_path {
            ensure!(
                !target.try_exists()?,
                "{} already exists; use Update File",
                target.display()
            );
        }
        let key = match &edit {
            Edit::Add(_) => path.clone(),
            Edit::Delete if path.is_symlink() => path.clone(),
            _ => {
                let resolved = path
                    .canonicalize()
                    .with_context(|| format!("Cannot resolve {name}"))?;
                if matches!(
                    &edit,
                    Edit::Update {
                        destination: None,
                        ..
                    }
                ) {
                    path = resolved.clone();
                }
                resolved
            }
        };
        ensure!(
            paths.insert(key),
            "Combine edits for {name} into one file section"
        );
        edits.push((path, edit));
    }
    ensure!(!edits.is_empty(), "Patch contains no file operations");
    ensure!(!cancel.is_cancelled(), "Patch cancelled before writing");
    let mut summary = String::new();
    for (path, edit) in edits {
        let change = edit.write(&path).with_context(|| format!(
            "Patch failed at {}. Check the workspace before retrying. Completed edits:\n{summary}", path.display()
        ))?;
        summary.push_str(&change);
        summary.push('\n');
    }
    Ok(summary)
}

impl Edit {
    fn write(self, path: &Path) -> Result<String> {
        let (contents, target, added) = match self {
            Self::Delete => {
                fs::remove_file(path)?;
                return Ok(format!("D {}", path.display()));
            }
            Self::Add(contents) => (contents, None, true),
            Self::Update {
                contents,
                destination,
            } => (contents, destination, false),
        };
        let output = target.as_deref().unwrap_or(path);
        let parent = output.parent().context("Missing parent directory")?;
        fs::create_dir_all(parent)?;
        let mut builder = tempfile::Builder::new();
        if added {
            builder.permissions(fs::Permissions::from_mode(0o666));
        }
        let mut staged = builder.tempfile_in(parent)?;
        staged.write_all(contents.as_bytes())?;
        if !added {
            staged
                .as_file()
                .set_permissions(fs::metadata(path)?.permissions())?;
        }
        if added || target.is_some() {
            staged.persist_noclobber(output)?;
        } else {
            staged.persist(output)?;
        }
        if let Some(target) = target {
            fs::remove_file(path).with_context(|| {
                format!("Wrote {}, but could not remove source", target.display())
            })?;
            Ok(format!("M {} -> {}", path.display(), target.display()))
        } else {
            Ok(format!(
                "{} {}",
                if added { "A" } else { "M" },
                path.display()
            ))
        }
    }
}

fn update(source: &str, mut changes: &[&str]) -> Result<String> {
    ensure!(!changes.is_empty(), "Empty update");
    let lines: Vec<_> = source.split_inclusive('\n').collect();
    let ending = if lines.first().is_some_and(|s| s.ends_with("\r\n")) {
        "\r\n"
    } else {
        "\n"
    };
    let mut result = String::new();
    let mut cursor = 0;
    while !changes.is_empty() {
        let mut start = cursor;
        if changes[0] == "@@" {
            changes = &changes[1..];
        } else if let Some(anchor) = changes[0].strip_prefix("@@ ") {
            start = locate(&lines, &[anchor], cursor, false)
                .with_context(|| format!("Cannot find context: {anchor}"))?
                + 1;
            changes = &changes[1..];
        }
        let count = changes
            .iter()
            .position(|s| s.starts_with("@@"))
            .unwrap_or(changes.len());
        let mut chunk;
        (chunk, changes) = changes.split_at(count);
        let eof = chunk.last() == Some(&"*** End of File");
        if eof {
            chunk = &chunk[..chunk.len() - 1];
        }
        ensure!(!chunk.is_empty(), "Expected changes after @@");
        let mut pattern = Vec::new();
        for line in chunk {
            if let Some(text) = line.strip_prefix([' ', '-']) {
                pattern.push(text);
            } else if line.is_empty() {
                pattern.push("");
            } else {
                ensure!(line.starts_with('+'), "Invalid patch line: {line}");
            }
        }
        let at = if pattern.is_empty() {
            lines.len()
        } else {
            locate(&lines, &pattern, start, eof)
                .with_context(|| format!("Expected lines not found:\n{}", pattern.join("\n")))?
        };
        for line in &lines[cursor..at] {
            result.push_str(line);
        }
        cursor = at;
        for line in chunk {
            if let Some(added) = line.strip_prefix('+') {
                if !result.is_empty() && !result.ends_with('\n') {
                    result.push_str(ending);
                }
                result.push_str(added);
                result.push_str(ending);
            } else {
                if !line.starts_with('-') {
                    result.push_str(lines[cursor]);
                }
                cursor += 1;
            }
        }
    }
    for line in &lines[cursor..] {
        result.push_str(line);
    }
    Ok(result)
}

fn locate(lines: &[&str], pattern: &[&str], start: usize, eof: bool) -> Option<usize> {
    let last = lines.len().checked_sub(pattern.len())?;
    let first = if eof { last.max(start) } else { start };
    for pass in 0..4 {
        for at in first..=last {
            if lines[at..].iter().zip(pattern).all(|(line, expected)| {
                let line = line.trim_end_matches(['\r', '\n']);
                match pass {
                    0 => line == *expected,
                    1 => line.trim_end() == expected.trim_end(),
                    2 => line.trim() == expected.trim(),
                    _ => line
                        .trim()
                        .chars()
                        .map(plain)
                        .eq(expected.trim().chars().map(plain)),
                }
            }) {
                return Some(at);
            }
        }
    }
    None
}

fn plain(c: char) -> char {
    match c {
        '‐'..='―' | '−' => '-',
        '‘'..='‛' => '\'',
        '“'..='‟' => '"',
        c if c.is_whitespace() => ' ',
        _ => c,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{code_mode::CodeMode, media::Part, shell::Shell};
    use std::sync::Arc;

    #[test]
    fn nested_patch_edits_multiple_files_and_preserves_matching_context() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::write(
            root.join("old name"),
            "old\r\nsection\r\n  keep — this  \nold\r\ntail\r\ntail\r\n",
        )
        .unwrap();
        fs::write(root.join("obsolete"), "gone").unwrap();
        let mode = CodeMode::new(Arc::new(Shell::new(root.into())), Arc::new(|_| Ok(())));
        let result = mode
            .exec_output(
                r#"text(await tools.apply_patch(`*** Begin Patch
*** Add File: nested/new
+alpha
+β
*** Delete File: obsolete
*** Update File: old name
*** Move to: nested/moved
@@ section
 keep - this
-old
+replaced
@@
-tail
+end
*** End of File
*** End Patch`));"#,
                "patch",
                &CancellationToken::new(),
            )
            .unwrap();
        assert!(!result.failed, "{}", result.summary());
        assert!(matches!(result.parts.last(), Some(Part::InputText {text}) if text == "{}"));
        assert!(!root.join("obsolete").exists());
        assert!(!root.join("old name").exists());
        assert_eq!(
            fs::read_to_string(root.join("nested/new")).unwrap(),
            "alpha\nβ\n"
        );
        assert_eq!(
            fs::read_to_string(root.join("nested/moved")).unwrap(),
            "old\r\nsection\r\n  keep — this  \nreplaced\r\ntail\r\nend\r\n"
        );
    }

    #[test]
    fn updates_follow_symlinks_without_overwriting_another_edit_to_the_same_file() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let path = root.join("script");
        fs::write(&path, "first\nsecond\n").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o750)).unwrap();
        std::os::unix::fs::symlink("script", root.join("alias")).unwrap();
        let cancel = CancellationToken::new();
        let patch = "*** Begin Patch\n*** Update File: alias\n@@\n-first\n+changed\n";
        let conflict = format!("{patch}*** Update File: script\n@@\n-second\n+lost\n*** End Patch");
        assert!(apply(root, &conflict, &cancel).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "first\nsecond\n");
        apply(root, &format!("{patch}*** End Patch"), &cancel).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "changed\nsecond\n");
        assert_eq!(
            fs::metadata(path).unwrap().permissions().mode() & 0o777,
            0o750
        );
        assert!(root.join("alias").is_symlink());
    }

    #[test]
    fn failed_match_rejects_before_writing_other_files() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::write(root.join("current"), "changed\n").unwrap();
        let mode = CodeMode::new(Arc::new(Shell::new(root.into())), Arc::new(|_| Ok(())));
        let result = mode
            .exec_output(
                r#"await tools.apply_patch(`*** Begin Patch
*** Add File: extra
+new
*** Update File: current
@@
-outdated
+modified
*** End Patch`);"#,
                "patch",
                &CancellationToken::new(),
            )
            .unwrap();
        assert!(result.failed);
        assert!(!root.join("extra").exists());
        assert_eq!(
            fs::read_to_string(root.join("current")).unwrap(),
            "changed\n"
        );
    }
}
