//! End-to-end exit contract for the gitignore-aware walk. Every command runs
//! with user config, XDG dirs and git config isolated, so only the fixture
//! decides the result.

use std::fs;
use std::path::Path;
use std::process::{Command, Output};

fn isolated(dir: &Path, home: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_whitespace"));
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
    let out = Command::new("git")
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
    let text = format!("{}{}", stderr(&out), String::from_utf8_lossy(&out.stdout));
    assert!(text.contains("dirty.txt"), "want dirty.txt named in {text}");
}
