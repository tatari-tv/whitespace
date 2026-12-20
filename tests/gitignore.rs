//! End-to-end exit contract for the gitignore-aware walk. Every command runs
//! with user config, XDG dirs and git config isolated, so only the fixture
//! decides the result.

use std::fs;
use std::path::Path;
use std::process::{Command, Output};

/// `git rev-parse --local-env-vars`: inherited from a hook, any of these
/// would point a fixture's git, or the binary's, at another repository.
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

fn isolated(dir: &Path, home: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_whitespace"));
    for var in GIT_LOCAL_ENV_VARS {
        cmd.env_remove(var);
    }
    cmd.current_dir(dir)
        .env("HOME", home)
        .env("XDG_CONFIG_HOME", home)
        .env("XDG_DATA_HOME", home)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null");
    cmd
}

fn run(args: &[&str], dir: &Path) -> Output {
    let home = tempfile::tempdir().unwrap();
    isolated(dir, home.path())
        .args(args)
        .arg(dir)
        .output()
        .expect("run whitespace")
}

fn git(dir: &Path, args: &[&str]) {
    let home = tempfile::tempdir().unwrap();
    let mut cmd = Command::new("git");
    for var in GIT_LOCAL_ENV_VARS {
        cmd.env_remove(var);
    }
    let out = cmd
        .current_dir(dir)
        .env("HOME", home.path())
        .env("XDG_CONFIG_HOME", home.path())
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
        .args(args)
        .output()
        .expect("run git");
    assert!(out.status.success(), "git {args:?}: {out:?}");
}

fn repo() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    git(dir.path(), &["init", "-q"]);
    dir
}

fn write(dir: &Path, rel: &str, content: &str) {
    let path = dir.join(rel);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, content).unwrap();
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

#[test]
fn ignored_dirty_file_check_exits_zero() {
    let repo = repo();
    write(repo.path(), ".gitignore", "gen/\n");
    write(repo.path(), "gen/out.txt", "dirty   \n");
    write(repo.path(), "keep.txt", "clean\n");
    let out = run(&["-r", "--check"], repo.path());
    assert_eq!(out.status.code(), Some(0), "{out:?}");
}

#[test]
fn ignored_dirty_file_fixer_leaves_it() {
    let repo = repo();
    write(repo.path(), ".gitignore", "gen/\n");
    write(repo.path(), "gen/out.txt", "dirty   \n");
    let out = run(&["-r"], repo.path());
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert_eq!(fs::read(repo.path().join("gen/out.txt")).unwrap(), b"dirty   \n");
}

#[test]
fn tracked_ignored_dirty_file_check_exits_one() {
    let repo = repo();
    write(repo.path(), "gen/out.txt", "dirty   \n");
    git(repo.path(), &["add", "gen/out.txt"]);
    write(repo.path(), ".gitignore", "gen/\n");
    let out = run(&["-r", "--check"], repo.path());
    assert_eq!(out.status.code(), Some(1), "{out:?}");
}

#[test]
fn same_file_not_ignored_check_exits_one() {
    let repo = repo();
    write(repo.path(), "gen/out.txt", "dirty   \n");
    let out = run(&["-r", "--check"], repo.path());
    assert_eq!(out.status.code(), Some(1), "{out:?}");
}

#[test]
fn no_gitignore_flag_check_exits_one() {
    let repo = repo();
    write(repo.path(), ".gitignore", "gen/\n");
    write(repo.path(), "gen/out.txt", "dirty   \n");
    let out = run(&["-r", "--check", "--no-gitignore"], repo.path());
    assert_eq!(out.status.code(), Some(1), "{out:?}");
}

#[test]
fn non_git_dir_check_exits_one() {
    let dir = tempfile::tempdir().unwrap();
    assert!(
        !dir.path().ancestors().any(|a| a.join(".git").exists()),
        "temp dir {} sits under a git work tree; the test would pass on the wrong tree",
        dir.path().display()
    );
    write(dir.path(), "dirty.txt", "dirty   \n");
    let out = run(&["-r", "--check"], dir.path());
    assert_eq!(out.status.code(), Some(1), "{out:?}");
}

#[test]
fn tracked_dotfile_check_exits_one() {
    let repo = repo();
    write(repo.path(), ".hidden", "dirty   \n");
    git(repo.path(), &["add", ".hidden"]);
    let out = run(&["-r", "--check"], repo.path());
    assert_eq!(out.status.code(), Some(1), "{out:?}");
}

#[test]
fn dash_root_is_a_path_not_stdin() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "-/dirty.txt", "dirty   \n");
    let home = tempfile::tempdir().unwrap();
    let out = isolated(dir.path(), home.path())
        .args(["-r", "--check", "-"])
        .output()
        .expect("run whitespace");
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.lines().any(|line| line.starts_with("-/dirty.txt")),
        "want the path in the caller's spelling, -/dirty.txt, in {stdout}"
    );
}

#[test]
fn dash_root_exclude_paths_match_caller_spelling() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "-/private/a.txt", "dirty   \n");
    write(dir.path(), "-/pub.txt", "clean\n");
    write(dir.path(), "cfg.yml", "exclude-paths:\n  - \"-/private\"\n");
    let home = tempfile::tempdir().unwrap();
    let out = isolated(dir.path(), home.path())
        .args(["-c", "cfg.yml", "-r", "--check", "-"])
        .output()
        .expect("run whitespace");
    assert_eq!(
        out.status.code(),
        Some(0),
        "-/private is excluded, as in v0.2.0: {out:?}"
    );
}

#[cfg(unix)]
#[test]
fn tracked_path_through_symlink_fixer_leaves_outside_file() {
    let top = tempfile::tempdir().unwrap();
    let repo = top.path().join("repo");
    fs::create_dir(&repo).unwrap();
    git(&repo, &["init", "-q"]);
    write(&repo, "gen/keep.txt", "clean\n");
    git(&repo, &["add", "gen/keep.txt"]);
    git(&repo, &["commit", "-q", "-m", "track"]);
    write(&repo, ".gitignore", "gen/\n");
    fs::remove_dir_all(repo.join("gen")).unwrap();
    write(top.path(), "outside/keep.txt", "dirty   \n");
    std::os::unix::fs::symlink("../outside", repo.join("gen")).unwrap();

    let out = run(&["-r"], &repo);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert_eq!(
        fs::read(top.path().join("outside/keep.txt")).unwrap(),
        b"dirty   \n",
        "the fixer wrote through the gen symlink"
    );
}

/// A directory with mode 0400 lists its names but cannot be searched, so its
/// files' metadata fails. v0.2.0 counts that as a scan failure; so must we,
/// with or without git rules.
#[cfg(unix)]
#[test]
fn unsearchable_dir_check_exits_one() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "top.txt", "clean\n");
    write(dir.path(), "sub/f.txt", "dirty   \n");
    let sub = dir.path().join("sub");
    fs::set_permissions(&sub, fs::Permissions::from_mode(0o400)).unwrap();
    if fs::metadata(sub.join("f.txt")).is_ok() {
        fs::set_permissions(&sub, fs::Permissions::from_mode(0o700)).unwrap();
        eprintln!("skipped: running as root, so mode 0400 does not stop the metadata read this test needs to fail");
        return;
    }

    let default = run(&["-r", "--check"], dir.path());
    let no_gitignore = run(&["-r", "--check", "--no-gitignore"], dir.path());
    fs::set_permissions(&sub, fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(default.status.code(), Some(1), "{default:?}");
    assert!(stderr(&default).contains("1 file(s) failed"), "{default:?}");
    assert_eq!(no_gitignore.status.code(), Some(1), "{no_gitignore:?}");
}

#[test]
fn repo_local_excludes_file_keeps_tracked_file_checked() {
    let repo = repo();
    write(repo.path(), "keep.txt", "dirty   \n");
    git(repo.path(), &["add", "keep.txt"]);
    git(repo.path(), &["commit", "-q", "-m", "keep"]);
    let empty = repo.path().join(".git/empty-excludes");
    fs::write(&empty, "").unwrap();
    git(repo.path(), &["config", "core.excludesFile", empty.to_str().unwrap()]);

    // The global excludes file hides *.txt from the walk; git reads the
    // repo-local core.excludesFile and does not ignore keep.txt.
    let home = tempfile::tempdir().unwrap();
    write(home.path(), "git/ignore", "*.txt\n");
    let out = isolated(repo.path(), home.path())
        .args(["-r", "--check"])
        .arg(repo.path())
        .output()
        .expect("run whitespace");
    assert_eq!(out.status.code(), Some(1), "{out:?}");
}

#[test]
fn inherited_git_index_file_does_not_hide_tracked_files() {
    let repo = repo();
    write(repo.path(), "gen/keep.txt", "dirty   \n");
    git(repo.path(), &["add", "gen/keep.txt"]);
    git(repo.path(), &["commit", "-q", "-m", "keep"]);
    write(repo.path(), ".gitignore", "gen/\n");

    let home = tempfile::tempdir().unwrap();
    let out = isolated(repo.path(), home.path())
        .env("GIT_INDEX_FILE", home.path().join("empty-index"))
        .args(["-r", "--check"])
        .arg(repo.path())
        .output()
        .expect("run whitespace");
    assert_eq!(out.status.code(), Some(1), "{out:?}");
}
