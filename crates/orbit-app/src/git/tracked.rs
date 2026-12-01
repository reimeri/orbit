//! Cache the last tracked diff, not working-tree contents. Git remains the
//! authority on file membership, attributes and the actual line counts.
use super::{FileVersion, git, local_command, successful};
use std::{
    ffi::OsStr,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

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
    versions: Vec<Option<FileVersion>>,
    attributes: Vec<u8>,
    diff_config: Vec<u8>,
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
        versions: Vec::new(),
        attributes: Vec::new(),
        diff_config: Vec::new(),
    };
    if state.raw.is_empty() {
        return Some(state);
    }
    // A very large change set can still be counted normally: don't retain an
    // unbounded snapshot or exceed Git's command-line argument limit.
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
    let mut attrs = local_command(root);
    attrs.args(["check-attr", "-z", "--all", "--"]).args(&paths);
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
        attrs.output(),
        git(
            root,
            &["config", "--null", "--get-regexp", r"^(diff|core)\."]
        )
    );
    state.index = successful(index.ok()?).ok()?;
    state.attributes = successful(attrs.ok()?).ok()?;
    if state
        .attributes
        .split(|&b| b == 0)
        .skip(1)
        .step_by(3)
        .any(|a| a == b"filter")
    {
        return None;
    }
    let config = config.ok()?;
    if !config.status.success() && config.status.code() != Some(1) {
        return None;
    }
    state.diff_config = config.stdout;
    tokio::task::spawn_blocking(move || {
        for path in paths {
            state
                .versions
                .push(FileVersion::at(&state.root.join(path)).ok()?);
        }
        Some(state)
    })
    .await
    .expect("tracked file metadata worker")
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
        if let Some(key) = before
            && tracked_state(root, base).await.as_ref() == Some(&key)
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
