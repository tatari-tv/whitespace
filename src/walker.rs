use crate::config::Config;
use crate::ports::fs::FileSystem;
use eyre::{Result, eyre};
use ignore::WalkBuilder;
use log::{debug, warn};
use std::collections::HashSet;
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
        let root = if root == Path::new("-") { PathBuf::from("./-") } else { root.to_path_buf() };

        let mut files = Vec::new();
        let mut errors = 0;

        let config = Arc::clone(&self.config);
        let walker = WalkBuilder::new(&root)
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
            .filter_entry(move |e| !is_excluded_path(&config.exclude_paths, e.path()))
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
                    self.consider(entry.path(), &mut files, &mut errors);
                }
                Err(e) => {
                    warn!("Error accessing path during walk: {}", e);
                    errors += 1;
                }
            }
        }

        if self.gitignore && self.fs.is_dir(&root) {
            match tracked_ignored(&root) {
                Ok(Some(tracked)) => {
                    let seen: HashSet<PathBuf> = files.iter().cloned().collect();
                    for rel in tracked {
                        if !recursive && rel.components().count() != 1 {
                            continue;
                        }
                        let path = root.join(&rel);
                        if seen.contains(&path) {
                            continue;
                        }
                        debug!("Adding back tracked file git's rules ignore: {}", path.display());
                        self.consider(&path, &mut files, &mut errors);
                    }
                }
                Ok(None) => debug!("Not inside a git work tree, no tracked add-back: {}", root.display()),
                Err(e) => {
                    warn!("Error listing tracked ignored files: {}", e);
                    errors += 1;
                }
            }
        }

        debug!("Collected {} files for processing, {} walk errors", files.len(), errors);
        Ok((files, errors))
    }

    /// Apply the per-path filter chain shared by the walk and the tracked
    /// add-back: directories, symlinks and missing paths are skipped, then
    /// `should_process_file` decides.
    fn consider(&self, path: &Path, files: &mut Vec<PathBuf>, errors: &mut usize) {
        if self.fs.is_dir(path) {
            return;
        }

        if self.fs.is_symlink(path) {
            debug!("Skipping symlink: {}", path.display());
            return;
        }

        // A tracked file deleted from the work tree is still in the index;
        // the walk would never have seen it, so it is neither file nor error.
        if !self.fs.exists(path) {
            debug!("Skipping path missing from the work tree: {}", path.display());
            return;
        }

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

/// Tracked files under `root` that git's ignore rules match, relative to
/// `root`. The `ignore` crate never reads the index, so without this a tracked
/// file under an ignored pattern would silently drop out of coverage.
///
/// `Ok(None)` when `root` is not inside a git work tree (no `git` call);
/// `Err` when `git` is missing or fails inside one, so the caller fails closed.
fn tracked_ignored(root: &Path) -> Result<Option<Vec<PathBuf>>> {
    let absolute = root
        .canonicalize()
        .map_err(|e| eyre!("could not resolve {}: {}", root.display(), e))?;
    if !absolute.ancestors().any(|dir| dir.join(".git").exists()) {
        return Ok(None);
    }

    let output = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["ls-files", "-z", "-c", "-i", "--exclude-standard", "--", "."])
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
    debug!(
        "git lists {} tracked ignored files under {}",
        paths.len(),
        root.display()
    );
    Ok(Some(paths))
}

#[cfg(unix)]
fn path_from_bytes(raw: &[u8]) -> Result<PathBuf> {
    use std::os::unix::ffi::OsStrExt;
    Ok(PathBuf::from(std::ffi::OsStr::from_bytes(raw)))
}

#[cfg(not(unix))]
fn path_from_bytes(raw: &[u8]) -> Result<PathBuf> {
    String::from_utf8(raw.to_vec())
        .map(PathBuf::from)
        .map_err(|e| eyre!("git listed a non-UTF-8 path: {}", e))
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
        let status = std::process::Command::new("git")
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
    }

    /// Serializes the tests that change the process working directory.
    static CWD_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn dash_root_is_a_path_not_stdin() {
        let _guard = CWD_LOCK.lock().unwrap();
        let temp_dir = TempDir::new().unwrap();
        write(temp_dir.path(), "-/file.txt", "content");

        let previous = std::env::current_dir().unwrap();
        std::env::set_current_dir(temp_dir.path()).unwrap();
        let walker = FileWalker::new(create_test_config(), Arc::new(RealFs));
        let result = walker.collect_files_counted(Path::new("-"), true);
        std::env::set_current_dir(previous).unwrap();

        let (files, errors) = result.unwrap();
        assert_eq!(files, vec![PathBuf::from("./-/file.txt")]);
        assert_eq!(errors, 0);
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
}
