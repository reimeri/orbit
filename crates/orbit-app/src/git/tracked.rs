//! Cache the last tracked diff, not working-tree contents. Git remains the
//! authority on file membership, attributes and the actual line counts.
use super::{FileVersion, git, local_command, successful};
use std::{
    ffi::OsStr,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    process::Stdio,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::io::AsyncWriteExt;

#[derive(Default)]
pub(super) struct Cache(Mutex<Option<CachedDiff>>);

struct CachedDiff {
    key: TrackedState,
    detailed: bool,
    at: Instant,
    output: Arc<[u8]>,
}

#[derive(PartialEq)]
struct TrackedState {
    root: PathBuf,
    base: String,
    raw: Vec<u8>,
    index: Vec<u8>,
    paths: Vec<PathBuf>,
    versions: Vec<Option<FileVersion>>,
    attributes: Vec<u8>,
    diff_config: Vec<u8>,
}

/// Pass paths over stdin (`--stdin -z`) so large dirty sets never hit `ARG_MAX`.
async fn check_attributes(root: &Path, paths: &[PathBuf]) -> Option<Vec<u8>> {
    let mut cmd = local_command(root);
    cmd.args(["check-attr", "--stdin", "-z", "--all"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().ok()?;
    let mut stdin = child.stdin.take()?;
    let mut payload = Vec::new();
    for path in paths {
        payload.extend_from_slice(path.as_os_str().as_bytes());
        payload.push(0);
    }
    let write = async move {
        stdin.write_all(&payload).await?;
        drop(stdin);
        Ok::<_, std::io::Error>(())
    };
    let (write_res, out) = tokio::join!(write, child.wait_with_output());
    write_res.ok()?;
    successful(out.ok()?).ok()
}

/// diff-index compares HEAD/index/worktree without computing line counts. An
/// unstaged file's raw record normally has an all-zero object ID, so raw bytes
/// alone cannot distinguish consecutive edits to the same already-dirty file.
async fn tracked_state(root: &Path, base: &str) -> Option<TrackedState> {
    let output = git(
        root,
        &[
            "diff-index",
            "--raw",
            "--no-abbrev",
            "--no-renames",
            "--ignore-submodules=none",
            "-z",
            base,
            "--",
        ],
    )
    .await
    .ok()?;
    if !output.status.success() {
        return None;
    }
    let raw = output.stdout;
    let mut state = TrackedState {
        root: root.into(),
        base: base.into(),
        raw,
        index: Vec::new(),
        paths: Vec::new(),
        versions: Vec::new(),
        attributes: Vec::new(),
        diff_config: Vec::new(),
    };
    if state.raw.is_empty() {
        return Some(state);
    }
    if state.raw.len() > 1024 * 1024 {
        return None;
    }
    let mut paths = Vec::new();
    let mut records = state.raw.strip_suffix(&[0])?.split(|&b| b == 0);
    while let Some(header) = records.next() {
        if header.starts_with(b":160000")
            || header.get(8..14) == Some(b"160000")
            || header.ends_with(b" U")
        {
            return None;
        }
        paths.push(PathBuf::from(OsStr::from_bytes(records.next()?)));
    }

    // Ask Git for the effective attributes, including untracked .gitattributes,
    // info/attributes and global settings. External clean filters can depend on
    // arbitrary state, so don't try to cache their output.
    // text=auto conversion can depend on the staged blob, even when diff-index
    // reports an all-zero worktree OID and the file itself hasn't changed.
    let index_args = [
        "diff-index",
        "--cached",
        "--no-renames",
        "--no-abbrev",
        "--raw",
        "-z",
        base,
        "--",
    ];
    let (index, attrs, config) = tokio::join!(
        git(root, &index_args),
        check_attributes(root, &paths),
        git(
            root,
            &["config", "--null", "--get-regexp", r"^(diff|core)\."]
        )
    );
    state.index = successful(index.ok()?).ok()?;
    state.attributes = attrs?;
    // `check-attr -z` emits `path\0attr\0value\0` triples. Only an active
    // clean/smudge filter disables caching (`-filter`/`!filter` report unset/unspecified).
    let fields: Vec<_> = state
        .attributes
        .strip_suffix(&[0])
        .unwrap_or(&state.attributes)
        .split(|&b| b == 0)
        .collect();
    if fields.as_chunks::<3>().0.iter().any(|[_, attr, value]| {
        *attr == b"filter" && *value != b"unset" && *value != b"unspecified"
    }) {
        return None;
    }
    let config = config.ok()?;
    if !config.status.success() && config.status.code() != Some(1) {
        return None;
    }
    state.diff_config = config.stdout;
    state.paths = paths;
    tokio::task::spawn_blocking(move || {
        for path in &state.paths {
            state
                .versions
                .push(FileVersion::at(&state.root.join(path)).ok()?);
        }
        Some(state)
    })
    .await
    .expect("tracked file metadata worker")
}

async fn versions_unchanged(
    root: PathBuf,
    paths: Vec<PathBuf>,
    expected: Vec<Option<FileVersion>>,
) -> bool {
    tokio::task::spawn_blocking(move || {
        paths
            .iter()
            .zip(expected.iter())
            .all(|(path, prev)| FileVersion::at(&root.join(path)).ok().as_ref() == Some(prev))
    })
    .await
    .unwrap_or(false)
}

fn output_matches_paths(mut output: &[u8], detailed: bool, expected: &[PathBuf]) -> bool {
    let expected: std::collections::HashSet<&Path> =
        expected.iter().map(PathBuf::as_path).collect();
    if detailed {
        let mut raw_paths = std::collections::HashSet::new();
        while output.starts_with(b":") {
            let Some(sep) = output.iter().position(|&b| b == 0) else {
                return false;
            };
            let rest = &output[sep + 1..];
            let Some(sep) = rest.iter().position(|&b| b == 0) else {
                return false;
            };
            let (path, rest) = (&rest[..sep], &rest[sep + 1..]);
            let path = Path::new(OsStr::from_bytes(path));
            if !expected.contains(path) {
                return false;
            }
            raw_paths.insert(path);
            output = rest;
        }
        if raw_paths.len() != expected.len() {
            return false;
        }
    }
    let mut stat_paths = std::collections::HashSet::new();
    for record in output.split(|&b| b == 0).filter(|r| !r.is_empty()) {
        let mut fields = record.splitn(3, |&b| b == b'\t');
        let Some(name) = fields.nth(2) else {
            return false;
        };
        let path = Path::new(OsStr::from_bytes(name));
        if !expected.contains(path) {
            return false;
        }
        stat_paths.insert(path);
    }
    stat_paths.len() == expected.len()
}

impl Cache {
    pub(super) async fn diff(
        &self,
        root: &Path,
        base: &str,
        detailed: bool,
    ) -> Result<Arc<[u8]>, String> {
        let before = tracked_state(root, base).await;
        if before.as_ref().is_some_and(|s| s.raw.is_empty()) {
            return Ok(Arc::default());
        }
        // Periodic full refresh in addition to the per-poll validation.
        if let Some(key) = &before
            && let Some(cache) = self.0.lock().expect("tracked diff").as_ref()
            && cache.detailed == detailed
            && &cache.key == key
            && cache.at.elapsed() < Duration::from_secs(60)
        {
            return Ok(cache.output.clone());
        }
        let mut args = vec![
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--no-renames",
            "--numstat",
            "-z",
        ];
        if detailed {
            args.push("--raw");
        }
        args.extend([base, "--"]);
        let output: Arc<[u8]> = successful(git(root, &args).await?)?.into();
        // Verify both path membership in the diff output and file stamps before
        // caching so a file dirtied during `git diff` is never cached under an
        // earlier key.
        if let Some(key) = before
            && output_matches_paths(&output, detailed, &key.paths)
            && versions_unchanged(key.root.clone(), key.paths.clone(), key.versions.clone()).await
        {
            *self.0.lock().expect("tracked diff") = Some(CachedDiff {
                key,
                detailed,
                at: Instant::now(),
                output: output.clone(),
            });
        }
        Ok(output)
    }
}
