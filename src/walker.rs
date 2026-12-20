use crate::config::Config;
use crate::ports::fs::FileSystem;
use eyre::{Result, eyre};
use ignore::WalkBuilder;
use log::{debug, warn};
use std::collections::{HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

pub struct FileWalker<F: FileSystem> {
    config: Arc<Config>,
    fs: Arc<F>,
    gitignore: bool,
}

impl<F: FileSystem> FileWalker<F> {
    pub fn new(config: Arc<Config>, fs: Arc<F>) -> Self {
        Self {
            config,
            fs,
            gitignore: true,
        }
    }

    /// Honor git's ignore rules (`.gitignore`, `.git/info/exclude`, the global
    /// excludes file) inside a git work tree. `false` is the pre-gitignore walk.
    pub fn with_gitignore(mut self, gitignore: bool) -> Self {
        self.gitignore = gitignore;
        self
    }

    pub fn collect_files(&self, root: &Path, recursive: bool) -> Result<Vec<PathBuf>> {
        Ok(self.collect_files_counted(root, recursive)?.0)
    }

    /// Like `collect_files`, plus the count of entries the walk could not
    /// read: a descendant it could not open, an ignore file that failed to
    /// parse, a failed `git ls-files` inside a work tree, or an eligible file
    /// whose metadata failed. Deliberate filters (exclusions, git-ignored
    /// paths, binary extensions, size) are not counted. `--check` fails on a
    /// non-zero count.
    pub fn collect_files_counted(&self, root: &Path, recursive: bool) -> Result<(Vec<PathBuf>, usize)> {
        debug!(
            "Starting file collection from: {} (recursive={}, gitignore={})",
            root.display(),
            recursive,
            self.gitignore
        );

        // `ignore` never runs `filter_entry` on the root (depth 0), so an
        // excluded root has to be pruned here or it would be walked.
        if is_excluded_path(&self.config.exclude_paths, root) {
            debug!("Root excluded by exclude-paths pattern: {}", root.display());
            return Ok((Vec::new(), 0));
        }

        // `ignore` reads a bare `-` as stdin; a target named `-` is a path.
        // Only the walker sees `./-`: exclusions match, and results come
        // back, in the caller's spelling (`-/...`), as v0.2.0 had them.
        let dash_root = root == Path::new("-");
        let walk_root = if dash_root { PathBuf::from("./-") } else { root.to_path_buf() };

        let mut files = Vec::new();
        let mut errors = 0;
        let mut nested_repos = Vec::new();
        // Every path the walk yielded, eligible or not: the tracked add-back
        // re-checks only what the walk hid.
        let mut seen: HashSet<PathBuf> = HashSet::new();

        let config = Arc::clone(&self.config);
        let walker = WalkBuilder::new(&walk_root)
            .git_ignore(self.gitignore)
            .git_exclude(self.gitignore)
            .git_global(self.gitignore)
            .parents(self.gitignore)
            .require_git(true)
            .ignore(false)
            .hidden(false)
            .follow_links(false)
            .max_depth(if recursive { None } else { Some(1) })
            // Prune excluded paths before descending: an unreadable directory
            // under `node_modules/` is never scanned, so it is not a scan failure.
            .filter_entry(move |e| !is_excluded_path(&config.exclude_paths, &caller_spelling(dash_root, e.path())))
            .build();

        for entry in walker {
            match entry {
                Ok(entry) => {
                    // A child directory's ignore-file parse error rides on its
                    // own entry, so read it before the directory skip below.
                    if let Some(e) = entry.error() {
                        warn!("Error reading ignore rules during walk: {}", e);
                        errors += 1;
                    }
                    let path = caller_spelling(dash_root, entry.path());
                    if self.gitignore
                        && recursive
                        && entry.depth() > 0
                        && entry.file_type().is_some_and(|t| t.is_dir())
                        && self.fs.symlink_metadata(&path.join(".git")).is_ok()
                    {
                        debug!("Nested git repository found during walk: {}", path.display());
                        nested_repos.push(path.clone());
                    }
                    seen.insert(path.clone());
                    self.consider_walked(&path, &mut files, &mut errors);
                }
                Err(e) => {
                    warn!("Error accessing path during walk: {}", e);
                    errors += 1;
                }
            }
        }

        if self.gitignore && self.fs.is_dir(&walk_root) {
            // The root's own repo (if any) first, then every repository the
            // walk crossed into, then every submodule an index lists: each
            // repo's index is the only record of its tracked files, and the
            // walk's matchers can disagree with git (a repo-local
            // `core.excludesFile`, a submodule under an ignored path).
            let mut bases: VecDeque<PathBuf> = VecDeque::from([root.to_path_buf()]);
            bases.extend(nested_repos);
            let mut queued: HashSet<PathBuf> = bases.iter().cloned().collect();
            while let Some(base) = bases.pop_front() {
                let git_dir = if base.as_path() == root { walk_root.as_path() } else { base.as_path() };
                match tracked_files(git_dir) {
                    Ok(Some(tracked)) => {
                        let mut submodules = Vec::new();
                        for rel in tracked {
                            let path = base.join(&rel);
                            if !recursive && path.strip_prefix(root).map_or(true, |r| r.components().count() != 1) {
                                continue;
                            }
                            self.consider_tracked(root, &path, &mut seen, &mut files, &mut submodules, &mut errors);
                        }
                        if recursive {
                            for submodule in submodules {
                                if queued.insert(submodule.clone()) {
                                    debug!("Submodule found in the index: {}", submodule.display());
                                    bases.push_back(submodule);
                                }
                            }
                        }
                    }
                    Ok(None) => debug!("Not inside a git work tree, no tracked add-back: {}", base.display()),
                    Err(e) => {
                        warn!("Error listing tracked ignored files: {}", e);
                        errors += 1;
                    }
                }
            }
        }

        debug!("Collected {} files for processing, {} walk errors", files.len(), errors);
        Ok((files, errors))
    }

    /// The per-path filter for a walk entry, exactly as v0.2.0 ran it:
    /// directories and symlinks are skipped, then `should_process_file`
    /// decides. A path whose metadata cannot be read is an error, whatever
    /// the reason; a walk entry is never "missing".
    fn consider_walked(&self, path: &Path, files: &mut Vec<PathBuf>, errors: &mut usize) {
        if self.fs.is_dir(path) {
            return;
        }

        if self.fs.is_symlink(path) {
            debug!("Skipping symlink: {}", path.display());
            return;
        }

        self.push_if_eligible(path, files, errors);
    }

    /// The per-path filter for a tracked file the walk did not yield. `git`
    /// lists index paths, not what is on disk, so before the walk's filters:
    ///
    /// - a path the walk already yielded, or this pass already took, is
    ///   skipped (an unmerged index lists a path once per stage, and nested
    ///   repos can overlap the root's)
    /// - a path under an `exclude-paths` pattern is skipped before any disk read
    /// - a path through a symlink anywhere below `root` is skipped: v0.2.0
    ///   never follows a symlink, so the fixer must not write through one
    /// - a path missing from the work tree (`NotFound` on any component) is
    ///   skipped: a deleted tracked file was never part of the walk
    /// - any other `symlink_metadata` failure is a walk error
    /// - a directory holding `.git` is a submodule (a gitlink entry), pushed
    ///   to `submodules` for its own add-back
    fn consider_tracked(
        &self,
        root: &Path,
        path: &Path,
        seen: &mut HashSet<PathBuf>,
        files: &mut Vec<PathBuf>,
        submodules: &mut Vec<PathBuf>,
        errors: &mut usize,
    ) {
        if !seen.insert(path.to_path_buf()) {
            return;
        }

        if is_excluded_path(&self.config.exclude_paths, path) {
            debug!("Tracked path excluded by exclude-paths pattern: {}", path.display());
            return;
        }

        let Ok(below_root) = path.strip_prefix(root) else {
            warn!(
                "Tracked path outside the walk root {}: {}",
                root.display(),
                path.display()
            );
            *errors += 1;
            return;
        };

        let mut current = root.to_path_buf();
        let mut leaf = None;
        for component in below_root.components() {
            current.push(component);
            match self.fs.symlink_metadata(&current) {
                Ok(meta) if meta.is_symlink => {
                    debug!(
                        "Skipping tracked path through a symlink ({}): {}",
                        current.display(),
                        path.display()
                    );
                    return;
                }
                Ok(meta) => leaf = Some(meta),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    debug!("Skipping tracked path missing from the work tree: {}", path.display());
                    return;
                }
                Err(e) => {
                    warn!(
                        "Could not read {} for tracked path {}: {}",
                        current.display(),
                        path.display(),
                        e
                    );
                    *errors += 1;
                    return;
                }
            }
        }

        if leaf.is_none_or(|meta| meta.is_dir) {
            if self.fs.symlink_metadata(&path.join(".git")).is_ok() {
                submodules.push(path.to_path_buf());
            }
            return;
        }

        debug!("Adding back tracked file the walk did not yield: {}", path.display());
        self.push_if_eligible(path, files, errors);
    }

    fn push_if_eligible(&self, path: &Path, files: &mut Vec<PathBuf>, errors: &mut usize) {
        match self.should_process_file(path) {
            Some(true) => {
                debug!("Adding file for processing: {}", path.display());
                files.push(path.to_path_buf());
            }
            Some(false) => debug!("Filtering out file: {}", path.display()),
            None => *errors += 1,
        }
    }

    /// `Some(true)` to process, `Some(false)` for a deliberate filter, `None`
    /// when the file's metadata could not be read.
    fn should_process_file(&self, path: &Path) -> Option<bool> {
        // Check if path matches exclusion patterns
        if is_excluded_path(&self.config.exclude_paths, path) {
            debug!("Path excluded by exclude-paths pattern: {}", path.display());
            return Some(false);
        }

        // Check if filename matches exclusion patterns
        if self.is_excluded_file(path) {
            debug!("File excluded by exclude-files pattern: {}", path.display());
            return Some(false);
        }

        // Check if file has binary extension
        if self.has_binary_extension(path) {
            debug!("File excluded by binary extension: {}", path.display());
            return Some(false);
        }

        // Check file size using FileSystem trait
        match self.fs.metadata(path) {
            Ok(metadata) => {
                if metadata.len > self.config.processing.max_file_size {
                    debug!("File too large ({}): {}", metadata.len, path.display());
                    return Some(false);
                }
            }
            Err(_) => {
                warn!("Could not read metadata for: {}", path.display());
                return None;
            }
        }

        Some(true)
    }

    fn is_excluded_file(&self, path: &Path) -> bool {
        if let Some(filename) = path.file_name() {
            let filename_str = filename.to_string_lossy();

            for pattern in &self.config.exclude_files {
                if let Ok(glob_pattern) = glob::Pattern::new(pattern)
                    && glob_pattern.matches(&filename_str)
                {
                    return true;
                }
            }
        }

        false
    }

    fn has_binary_extension(&self, path: &Path) -> bool {
        if let Some(filename) = path.file_name() {
            let filename_str = filename.to_string_lossy();

            for pattern in &self.config.exclude_binary_extensions {
                if let Ok(glob_pattern) = glob::Pattern::new(pattern)
                    && glob_pattern.matches(&filename_str)
                {
                    return true;
                }
            }
        }

        false
    }
}

/// `path` as the caller spelled the root: the `./-` rewrite that keeps
/// `ignore` off stdin is stripped back to `-/...`.
fn caller_spelling(dash_root: bool, path: &Path) -> PathBuf {
    if dash_root {
        path.strip_prefix(".").unwrap_or(path).to_path_buf()
    } else {
        path.to_path_buf()
    }
}

/// Whether `path` or any ancestor matches an `exclude-paths` glob. A free
/// function because `WalkBuilder::filter_entry` needs a `'static` closure,
/// which cannot borrow the walker.
fn is_excluded_path(exclude_paths: &[String], path: &Path) -> bool {
    let path_str = path.to_string_lossy();

    for pattern in exclude_paths {
        if let Ok(glob_pattern) = glob::Pattern::new(pattern)
            && glob_pattern.matches(&path_str)
        {
            return true;
        }

        // Also check if any parent directory matches the pattern
        for ancestor in path.ancestors() {
            let ancestor_str = ancestor.to_string_lossy();
            if let Ok(glob_pattern) = glob::Pattern::new(pattern)
                && glob_pattern.matches(&ancestor_str)
            {
                return true;
            }

            // Special handling for patterns like ".git/**"
            if pattern.ends_with("/**") {
                let base_pattern = &pattern[..pattern.len() - 3]; // Remove "/**"
                if ancestor.file_name().is_some_and(|name| {
                    glob::Pattern::new(base_pattern).is_ok_and(|base_glob| base_glob.matches(&name.to_string_lossy()))
                }) {
                    return true;
                }
            }
        }
    }

    false
}

/// Every variable `git rev-parse --local-env-vars` names. Inherited from a
/// hook or a wrapper, one of these points `git -C <root>` at another
/// repository or index, and the listing silently describes the wrong tree.
const GIT_LOCAL_ENV_VARS: &[&str] = &[
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_CONFIG",
    "GIT_CONFIG_PARAMETERS",
    "GIT_CONFIG_COUNT",
    "GIT_OBJECT_DIRECTORY",
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_IMPLICIT_WORK_TREE",
    "GIT_GRAFT_FILE",
    "GIT_INDEX_FILE",
    "GIT_NO_REPLACE_OBJECTS",
    "GIT_REPLACE_REF_BASE",
    "GIT_PREFIX",
    "GIT_SHALLOW_FILE",
    "GIT_COMMON_DIR",
];

/// Every tracked path under `root`, relative to `root`. The `ignore` crate
/// never reads the index, and its matchers can disagree with git's, so
/// without this a tracked file could silently drop out of coverage.
///
/// `Ok(None)` when `root` is not inside a git work tree (no `git` call);
/// `Err` when `git` is missing or fails inside one, so the caller fails closed.
fn tracked_files(root: &Path) -> Result<Option<Vec<PathBuf>>> {
    let absolute = root
        .canonicalize()
        .map_err(|e| eyre!("could not resolve {}: {}", root.display(), e))?;
    if !absolute.ancestors().any(|dir| dir.join(".git").exists()) {
        return Ok(None);
    }

    let mut command = Command::new("git");
    for var in GIT_LOCAL_ENV_VARS {
        command.env_remove(var);
    }
    let output = command
        .arg("-C")
        .arg(root)
        // `--deduplicate`: an unmerged path is listed once per index stage.
        .args(["ls-files", "-z", "-c", "--deduplicate", "--", "."])
        .output()
        .map_err(|e| eyre!("could not run git in {}: {}", root.display(), e))?;
    if !output.status.success() {
        return Err(eyre!(
            "git ls-files failed in {} ({}): {}",
            root.display(),
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }

    let mut paths = Vec::new();
    for raw in output.stdout.split(|b| *b == 0).filter(|raw| !raw.is_empty()) {
        paths.push(path_from_bytes(raw)?);
    }
    debug!("git lists {} tracked files under {}", paths.len(), root.display());
    Ok(Some(paths))
}

// One function with the platform split inside it: a whole `cfg(not(unix))`
// function is a mutant no Linux test run can kill.
fn path_from_bytes(raw: &[u8]) -> Result<PathBuf> {
    #[cfg(unix)]
    let path = {
        use std::os::unix::ffi::OsStrExt;
        PathBuf::from(std::ffi::OsStr::from_bytes(raw))
    };
    #[cfg(not(unix))]
    let path = String::from_utf8(raw.to_vec())
        .map(PathBuf::from)
        .map_err(|e| eyre!("git listed a non-UTF-8 path: {}", e))?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ports::fs::RealFs;
    use std::fs;
    use tempfile::TempDir;

    fn create_test_config() -> Arc<Config> {
        Arc::new(Config::default())
    }

    /// RealFs for everything except `metadata`, which always fails.
    struct NoMetaFs;

    impl FileSystem for NoMetaFs {
        fn read(&self, path: &Path) -> Result<Vec<u8>> {
            RealFs.read(path)
        }
        fn write(&self, path: &Path, content: &[u8]) -> Result<()> {
            RealFs.write(path, content)
        }
        fn metadata(&self, path: &Path) -> Result<crate::ports::fs::FsMetadata> {
            Err(eyre::eyre!("no metadata: {}", path.display()))
        }
        fn is_dir(&self, path: &Path) -> bool {
            RealFs.is_dir(path)
        }
        fn is_file(&self, path: &Path) -> bool {
            RealFs.is_file(path)
        }
        fn is_symlink(&self, path: &Path) -> bool {
            RealFs.is_symlink(path)
        }
        fn exists(&self, path: &Path) -> bool {
            RealFs.exists(path)
        }
        fn symlink_metadata(&self, path: &Path) -> std::io::Result<crate::ports::fs::FsMetadata> {
            RealFs.symlink_metadata(path)
        }
    }

    /// RealFs, except every path reads as gone: `exists()` is false and
    /// `metadata()` fails, which is what a permission error looks like
    /// through `Path::exists`.
    struct GoneFs;

    impl FileSystem for GoneFs {
        fn read(&self, path: &Path) -> Result<Vec<u8>> {
            RealFs.read(path)
        }
        fn write(&self, path: &Path, content: &[u8]) -> Result<()> {
            RealFs.write(path, content)
        }
        fn metadata(&self, path: &Path) -> Result<crate::ports::fs::FsMetadata> {
            Err(eyre::eyre!("permission denied: {}", path.display()))
        }
        fn is_dir(&self, path: &Path) -> bool {
            RealFs.is_dir(path)
        }
        fn is_file(&self, path: &Path) -> bool {
            RealFs.is_file(path)
        }
        fn is_symlink(&self, path: &Path) -> bool {
            RealFs.is_symlink(path)
        }
        fn exists(&self, _path: &Path) -> bool {
            false
        }
        fn symlink_metadata(&self, path: &Path) -> std::io::Result<crate::ports::fs::FsMetadata> {
            RealFs.symlink_metadata(path)
        }
    }

    #[test]
    fn unreadable_walk_entry_counts_an_error_even_when_exists_is_false() {
        let temp_dir = TempDir::new().unwrap();
        fs::write(temp_dir.path().join("a.txt"), "content").unwrap();

        let walker = FileWalker::new(create_test_config(), Arc::new(GoneFs));
        let (files, errors) = walker.collect_files_counted(temp_dir.path(), true).unwrap();
        assert!(files.is_empty());
        assert_eq!(
            errors, 1,
            "a walk entry whose metadata fails is an error, never a missing file"
        );
    }

    #[test]
    fn test_metadata_failure_is_counted_not_filtered() {
        let temp_dir = TempDir::new().unwrap();
        let root = temp_dir.path();
        fs::write(root.join("a.txt"), "content").unwrap();
        fs::write(root.join("b.txt"), "content").unwrap();
        fs::write(root.join("skip.png"), "content").unwrap();

        let walker = FileWalker::new(create_test_config(), Arc::new(NoMetaFs));
        let (files, errors) = walker.collect_files_counted(root, true).unwrap();
        assert!(files.is_empty());
        assert_eq!(
            errors, 2,
            "the two eligible files fail; the binary extension is a filter"
        );
    }

    #[test]
    fn test_clean_walk_counts_no_errors() {
        let temp_dir = TempDir::new().unwrap();
        fs::write(temp_dir.path().join("a.txt"), "content").unwrap();
        let walker = FileWalker::new(create_test_config(), Arc::new(RealFs));
        let (files, errors) = walker.collect_files_counted(temp_dir.path(), true).unwrap();
        assert_eq!((files.len(), errors), (1, 0));
    }

    #[test]
    fn test_collect_files_recursive() {
        let temp_dir = TempDir::new().unwrap();
        let root = temp_dir.path();

        // Create test files
        fs::write(root.join("test.txt"), "content").unwrap();
        fs::create_dir(root.join("subdir")).unwrap();
        fs::write(root.join("subdir").join("nested.rs"), "content").unwrap();

        let config = create_test_config();
        let real_fs = Arc::new(RealFs);
        let walker = FileWalker::new(config, real_fs);

        let files = walker.collect_files(root, true).unwrap();
        assert_eq!(files.len(), 2);

        let filenames: Vec<String> = files
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().to_string())
            .collect();

        assert!(filenames.contains(&"test.txt".to_string()));
        assert!(filenames.contains(&"nested.rs".to_string()));
    }

    #[test]
    fn test_collect_files_non_recursive() {
        let temp_dir = TempDir::new().unwrap();
        let root = temp_dir.path();

        // Create test files
        fs::write(root.join("test.txt"), "content").unwrap();
        fs::create_dir(root.join("subdir")).unwrap();
        fs::write(root.join("subdir").join("nested.rs"), "content").unwrap();

        let config = create_test_config();
        let real_fs = Arc::new(RealFs);
        let walker = FileWalker::new(config, real_fs);

        let files = walker.collect_files(root, false).unwrap();
        assert_eq!(files.len(), 1);

        let filename = files[0].file_name().unwrap().to_string_lossy();
        assert_eq!(filename, "test.txt");
    }

    #[test]
    fn test_binary_extension_filtering() {
        let temp_dir = TempDir::new().unwrap();
        let root = temp_dir.path();

        // Create test files
        fs::write(root.join("test.txt"), "content").unwrap();
        fs::write(root.join("binary.exe"), "binary").unwrap();
        fs::write(root.join("library.so"), "binary").unwrap();

        let config = create_test_config();
        let real_fs = Arc::new(RealFs);
        let walker = FileWalker::new(config, real_fs);

        let files = walker.collect_files(root, false).unwrap();
        assert_eq!(files.len(), 1);

        let filename = files[0].file_name().unwrap().to_string_lossy();
        assert_eq!(filename, "test.txt");
    }

    #[test]
    fn test_exclude_paths_filtering() {
        let temp_dir = TempDir::new().unwrap();
        let root = temp_dir.path();

        // Create test files
        fs::write(root.join("test.txt"), "content").unwrap();
        fs::create_dir_all(root.join(".git")).unwrap();
        fs::write(root.join(".git").join("config"), "git config").unwrap();

        let config = create_test_config();
        let real_fs = Arc::new(RealFs);
        let walker = FileWalker::new(config, real_fs);

        let files = walker.collect_files(root, true).unwrap();
        assert_eq!(files.len(), 1);

        let filename = files[0].file_name().unwrap().to_string_lossy();
        assert_eq!(filename, "test.txt");
    }

    /// Run `git` in `dir` with a fixed identity and no global or system
    /// config, so the fixture never depends on the developer's git setup.
    fn git(dir: &Path, args: &[&str]) {
        let mut command = std::process::Command::new("git");
        for var in GIT_LOCAL_ENV_VARS {
            command.env_remove(var);
        }
        let status = command
            .arg("-C")
            .arg(dir)
            .args([
                "-c",
                "user.name=whitespace-test",
                "-c",
                "user.email=test@example.invalid",
            ])
            .args(["-c", "init.defaultBranch=main", "-c", "commit.gpgsign=false"])
            .args(args)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_SYSTEM", "/dev/null")
            .status()
            .unwrap();
        assert!(status.success(), "git {:?} failed in {}", args, dir.display());
    }

    fn git_repo() -> TempDir {
        let temp_dir = TempDir::new().unwrap();
        git(temp_dir.path(), &["init", "-q"]);
        temp_dir
    }

    fn write(root: &Path, rel: &str, content: &str) {
        let path = root.join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }

    fn relative_names(root: &Path, files: &[PathBuf]) -> Vec<String> {
        let mut names: Vec<String> = files
            .iter()
            .map(|p| p.strip_prefix(root).unwrap().to_string_lossy().to_string())
            .collect();
        names.sort();
        names
    }

    fn walk(root: &Path, gitignore: bool) -> (Vec<String>, usize) {
        let walker = FileWalker::new(create_test_config(), Arc::new(RealFs)).with_gitignore(gitignore);
        let (files, errors) = walker.collect_files_counted(root, true).unwrap();
        (relative_names(root, &files), errors)
    }

    fn assert_no_git_ancestor(dir: &Path) {
        let absolute = dir.canonicalize().unwrap();
        let ancestor = absolute.ancestors().find(|d| d.join(".git").exists());
        assert!(
            ancestor.is_none(),
            "fixture {} sits inside a git work tree ({:?}); the non-git case cannot be tested here",
            dir.display(),
            ancestor
        );
    }

    #[test]
    fn gitignored_dir_is_skipped() {
        let repo = git_repo();
        let root = repo.path();
        write(root, ".gitignore", "gen/\n");
        write(root, "keep.txt", "content");
        write(root, "gen/out.txt", "content");

        let (names, errors) = walk(root, true);
        assert_eq!(names, vec![".gitignore", "keep.txt"]);
        assert_eq!(errors, 0);
    }

    #[test]
    fn no_gitignore_scans_ignored_dir() {
        let repo = git_repo();
        let root = repo.path();
        write(root, ".gitignore", "gen/\n");
        write(root, "keep.txt", "content");
        write(root, "gen/out.txt", "content");

        let (names, errors) = walk(root, false);
        assert_eq!(names, vec![".gitignore", "gen/out.txt", "keep.txt"]);
        assert_eq!(errors, 0);
    }

    #[test]
    fn tracked_ignored_file_is_still_found() {
        let repo = git_repo();
        let root = repo.path();
        write(root, "gen/keep.txt", "content");
        git(root, &["add", "gen/keep.txt"]);
        git(root, &["commit", "-q", "-m", "track gen/keep.txt"]);
        write(root, ".gitignore", "gen/\n");
        write(root, "gen/untracked.txt", "content");

        let (names, errors) = walk(root, true);
        assert_eq!(names, vec![".gitignore", "gen/keep.txt"]);
        assert_eq!(errors, 0);
    }

    /// A repo whose index git cannot read: `git ls-files` exits 128.
    fn corrupt_index_repo() -> TempDir {
        let repo = git_repo();
        write(repo.path(), "keep.txt", "content");
        fs::write(repo.path().join(".git/index"), "garbage").unwrap();
        repo
    }

    #[test]
    fn failed_git_ls_files_counts_one_error() {
        let repo = corrupt_index_repo();
        let (names, errors) = walk(repo.path(), true);
        assert_eq!(names, vec!["keep.txt"]);
        assert_eq!(errors, 1, "a failed git ls-files inside a work tree fails closed");
    }

    #[test]
    fn no_gitignore_never_runs_git() {
        let repo = corrupt_index_repo();
        let (names, errors) = walk(repo.path(), false);
        assert_eq!(names, vec!["keep.txt"]);
        assert_eq!(errors, 0, "--no-gitignore scans as v0.2.0 did, without asking git");
    }

    #[test]
    fn non_recursive_adds_back_only_top_level_tracked_files() {
        let repo = git_repo();
        let root = repo.path();
        write(root, "top.txt", "content");
        write(root, "sub/deep.txt", "content");
        git(root, &["add", "top.txt", "sub/deep.txt"]);
        git(root, &["commit", "-q", "-m", "track both"]);
        write(root, ".gitignore", "top.txt\ndeep.txt\n");

        let walker = FileWalker::new(create_test_config(), Arc::new(RealFs));
        let (files, errors) = walker.collect_files_counted(root, false).unwrap();
        assert_eq!(relative_names(root, &files), vec![".gitignore", "top.txt"]);
        assert_eq!(errors, 0);
    }

    #[test]
    fn excluded_file_pattern_drops_the_file() {
        let temp_dir = TempDir::new().unwrap();
        let root = temp_dir.path();
        write(root, "keep.txt", "content");
        write(root, "Cargo.lock", "content");

        let (names, errors) = walk(root, false);
        assert_eq!(names, vec!["keep.txt"], "*.lock is in the default exclude-files");
        assert_eq!(errors, 0);
    }

    #[test]
    fn tracked_path_outside_the_root_counts_one_error() {
        let temp_dir = TempDir::new().unwrap();
        let other = TempDir::new().unwrap();
        let walker = FileWalker::new(create_test_config(), Arc::new(RealFs));
        let mut seen = HashSet::new();
        let mut files = Vec::new();
        let mut errors = 0;
        walker.consider_tracked(
            temp_dir.path(),
            &other.path().join("x.txt"),
            &mut seen,
            &mut files,
            &mut Vec::new(),
            &mut errors,
        );
        assert!(files.is_empty());
        assert_eq!(errors, 1);
    }

    #[test]
    fn tracked_dotfile_still_found() {
        let repo = git_repo();
        let root = repo.path();
        write(root, ".editorconfig", "root = true");
        write(root, ".github/workflows/ci.yml", "on: push");
        git(root, &["add", "."]);
        git(root, &["commit", "-q", "-m", "dotfiles"]);

        let (names, errors) = walk(root, true);
        assert_eq!(names, vec![".editorconfig", ".github/workflows/ci.yml"]);
        assert_eq!(errors, 0);
    }

    #[test]
    fn non_git_dir_scans_everything() {
        let temp_dir = TempDir::new().unwrap();
        let root = temp_dir.path();
        assert_no_git_ancestor(root);
        write(root, ".gitignore", "gen/\n");
        write(root, "gen/out.txt", "content");

        let (names, errors) = walk(root, true);
        assert_eq!(names, vec![".gitignore", "gen/out.txt"]);
        assert_eq!(errors, 0);
    }

    #[test]
    fn excluded_root_yields_nothing() {
        let temp_dir = TempDir::new().unwrap();
        let root = temp_dir.path().join("build");
        write(&root, "dirty.txt", "content ");

        let walker = FileWalker::new(create_test_config(), Arc::new(RealFs));
        let (files, errors) = walker.collect_files_counted(&root, true).unwrap();
        assert!(files.is_empty(), "an excluded root must not be walked: {:?}", files);
        assert_eq!(errors, 0);

        // Walking would report the missing root as an error; the root check
        // returns before any walk starts.
        let missing = temp_dir.path().join("build").join("missing");
        let (files, errors) = walker.collect_files_counted(&missing, true).unwrap();
        assert!(files.is_empty());
        assert_eq!(errors, 0, "an excluded root is never opened");
    }

    #[test]
    fn malformed_child_gitignore_counts_an_error() {
        let repo = git_repo();
        let root = repo.path();
        // `a[` would parse: gitignore matching allows an unclosed class, as
        // git does. A reversed range is a glob error in `globset`.
        write(root, "sub/.gitignore", "[z-a]\n");
        write(root, "sub/file.txt", "content");

        let (_, errors) = walk(root, true);
        assert_eq!(errors, 1, "a child ignore file that fails to parse is a walk error");
    }

    #[test]
    fn subdir_root_honors_repo_gitignore() {
        let repo = git_repo();
        let root = repo.path();
        write(root, ".gitignore", "gen/\n");
        write(root, "sub/keep.txt", "content");
        write(root, "sub/gen/out.txt", "content");

        let sub = root.join("sub");
        let (names, errors) = walk(&sub, true);
        assert_eq!(names, vec!["keep.txt"]);
        assert_eq!(errors, 0);
    }

    /// `git` that may fail (a conflicted merge exits non-zero).
    fn git_may_fail(dir: &Path, args: &[&str]) {
        let _ = std::process::Command::new("git")
            .arg("-C")
            .arg(dir)
            .args([
                "-c",
                "user.name=whitespace-test",
                "-c",
                "user.email=test@example.invalid",
            ])
            .args(["-c", "init.defaultBranch=main", "-c", "commit.gpgsign=false"])
            .args(args)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_SYSTEM", "/dev/null")
            .output()
            .unwrap();
    }

    /// A repo at `dir` tracking `gen/keep.txt`, with `gen/` then ignored.
    fn tracked_ignored_repo(dir: &Path) {
        fs::create_dir_all(dir).unwrap();
        git(dir, &["init", "-q"]);
        write(dir, "gen/keep.txt", "content");
        git(dir, &["add", "gen/keep.txt"]);
        git(dir, &["commit", "-q", "-m", "track gen/keep.txt"]);
        write(dir, ".gitignore", "gen/\n");
    }

    #[cfg(unix)]
    #[test]
    fn tracked_path_through_symlinked_dir_is_skipped() {
        let temp_dir = TempDir::new().unwrap();
        let root = temp_dir.path().join("repo");
        tracked_ignored_repo(&root);
        write(temp_dir.path(), "outside/keep.txt", "dirty   \n");
        fs::remove_dir_all(root.join("gen")).unwrap();
        std::os::unix::fs::symlink("../outside", root.join("gen")).unwrap();

        let (names, errors) = walk(&root, true);
        assert_eq!(
            names,
            vec![".gitignore"],
            "the add-back must not follow gen -> ../outside"
        );
        assert_eq!(errors, 0);
    }

    #[test]
    fn deleted_tracked_ignored_file_is_skipped_not_counted() {
        let repo = git_repo();
        let root = repo.path();
        tracked_ignored_repo(root);
        fs::remove_file(root.join("gen/keep.txt")).unwrap();

        let (names, errors) = walk(root, true);
        assert_eq!(names, vec![".gitignore"]);
        assert_eq!(
            errors, 0,
            "a tracked file deleted from the work tree is not a walk error"
        );
    }

    #[test]
    fn nested_repo_under_non_git_parent_adds_back_its_tracked_files() {
        let temp_dir = TempDir::new().unwrap();
        let parent = temp_dir.path();
        assert_no_git_ancestor(parent);
        tracked_ignored_repo(&parent.join("child"));
        write(&parent.join("child"), "gen/untracked.txt", "content");

        let (names, errors) = walk(parent, true);
        assert_eq!(names, vec!["child/.gitignore", "child/gen/keep.txt"]);
        assert_eq!(errors, 0);
    }

    #[test]
    fn nested_repo_inside_repo_adds_back_its_tracked_files() {
        let repo = git_repo();
        let outer = repo.path();
        write(outer, "top.txt", "content");
        git(outer, &["add", "top.txt"]);
        git(outer, &["commit", "-q", "-m", "top"]);
        tracked_ignored_repo(&outer.join("inner"));

        let (names, errors) = walk(outer, true);
        assert_eq!(names, vec!["inner/.gitignore", "inner/gen/keep.txt", "top.txt"]);
        assert_eq!(errors, 0);
    }

    #[test]
    fn submodule_under_ignored_path_adds_back_its_tracked_files() {
        let repo = git_repo();
        let outer = repo.path();
        let inner = outer.join("inner");
        fs::create_dir_all(&inner).unwrap();
        git(&inner, &["init", "-q"]);
        write(&inner, "src.txt", "content");
        git(&inner, &["add", "src.txt"]);
        git(&inner, &["commit", "-q", "-m", "inner"]);
        // A gitlink in the outer index, then the outer repo ignores its path.
        git(outer, &["add", "inner"]);
        git(outer, &["commit", "-q", "-m", "gitlink"]);
        write(outer, ".gitignore", "inner/\n");
        write(&inner, "untracked.txt", "content");

        let (names, errors) = walk(outer, true);
        assert_eq!(names, vec![".gitignore", "inner/src.txt"]);
        assert_eq!(errors, 0);
    }

    #[test]
    fn unmerged_tracked_ignored_file_is_listed_once() {
        let repo = git_repo();
        let root = repo.path();
        write(root, "gen.txt", "a\n");
        git(root, &["add", "gen.txt"]);
        git(root, &["commit", "-q", "-m", "base"]);
        git(root, &["checkout", "-q", "-b", "other"]);
        write(root, "gen.txt", "b\n");
        git(root, &["commit", "-q", "-a", "-m", "other"]);
        git(root, &["checkout", "-q", "main"]);
        write(root, "gen.txt", "c\n");
        git(root, &["commit", "-q", "-a", "-m", "main"]);
        git_may_fail(root, &["merge", "-q", "other"]);
        let stages = std::process::Command::new("git")
            .arg("-C")
            .arg(root)
            .args(["ls-files", "-s", "--", "gen.txt"])
            .output()
            .unwrap();
        assert_eq!(
            String::from_utf8_lossy(&stages.stdout).lines().count(),
            3,
            "the fixture needs an unmerged gen.txt (three index stages)"
        );
        write(root, ".gitignore", "gen.txt\n");

        let (names, errors) = walk(root, true);
        assert_eq!(names, vec![".gitignore", "gen.txt"]);
        assert_eq!(errors, 0);
    }

    #[cfg(unix)]
    #[test]
    fn unreadable_tracked_ignored_file_counts_an_error() {
        use std::os::unix::fs::PermissionsExt;
        let repo = git_repo();
        let root = repo.path();
        tracked_ignored_repo(root);
        let gen_dir = root.join("gen");
        fs::set_permissions(&gen_dir, fs::Permissions::from_mode(0o400)).unwrap();
        if fs::symlink_metadata(gen_dir.join("keep.txt")).is_ok() {
            fs::set_permissions(&gen_dir, fs::Permissions::from_mode(0o700)).unwrap();
            eprintln!("skipped: running as root, so mode 0400 does not stop the lstat this test needs to fail");
            return;
        }

        let (names, errors) = walk(root, true);
        fs::set_permissions(&gen_dir, fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(names, vec![".gitignore"]);
        assert_eq!(
            errors, 1,
            "only NotFound means missing; a permission error is a walk error"
        );
    }
}
