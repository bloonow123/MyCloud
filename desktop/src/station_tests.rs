use super::*;
use tempfile::tempdir;

fn station(root: &Path, name: &str) -> Checked<Station> {
    let cache = root.join(name);
    fs::create_dir(&cache)?;
    Station::new(
        &cache,
        root.join("remote.git").to_str().unwrap(),
        "knowledge",
    )
}

#[test]
fn only_github_and_an_explicit_data_branch_are_accepted() {
    assert!(validate("some-owner/note.repo", "personal/notes_2").is_ok());
    let url = "https://github.com/some-owner/note.repo.git";
    assert_eq!(address(url).unwrap(), url);
    for invalid in [
        "https://token@github.com/user/repo",
        "ssh://example.com/repo",
        "user/name/team",
        "user/..",
        "profile/repo?token=test",
        "org/repo\n",
    ] {
        assert!(validate(invalid, "knowledge").is_err());
    }
    for invalid in [
        "main",
        "MASTER",
        "HEAD",
        "refs/heads/test",
        "-x",
        "a/..",
        "x.lock",
        "a:b",
        "a*",
        "a//b",
        "name\n",
    ] {
        assert!(validate("u/r", invalid).is_err());
    }
    assert!(oid("--all").is_err());
    assert!(oid(&"f".repeat(40)).is_ok());
}

#[test]
fn orphan_branch_round_trip_and_simultaneous_publication() -> Checked<()> {
    let dir = tempdir()?;
    let root = dir.path();
    // Three private bare databases. No configuration or remote from the
    // source checkout is used, even when the tests run inside a Git hook.
    let remote = station(root, "remote.git")?;
    let a = station(root, "A")?;
    let b = station(root, "B")?;
    let src = root.join("本机 样例");
    fs::create_dir(&src)?;
    fs::create_dir(src.join("notes"))?;
    create(&src.join("manifest.json"), b"{}")?;
    let note = src.join("notes/welcome.md");
    let original = "甲\r\n乙\n";
    create(&note, original.as_bytes())?;
    assert_eq!(a.fetch()?, None);
    let first = a.prepare(&src, None)?;
    assert!(a.push(&first, Some(&first)).is_err());
    a.push(&first, None)?;
    assert_eq!(a.fetch()?.as_deref(), Some(first.as_str()));
    assert_eq!(b.fetch()?.as_deref(), Some(first.as_str()));
    assert_eq!(b.history(&first)?, std::slice::from_ref(&first));
    let dest = root.join("下载");
    fs::create_dir(&dest)?;
    b.export(&first, &dest)?;
    assert_eq!(
        fs::read(dest.join("notes/welcome.md"))?,
        original.as_bytes()
    );
    assert!(b.export(&first, &dest).is_err());
    fs::write(&note, b"changed on A")?;
    let left = a.prepare(&src, Some(&first))?;
    // An application restart cannot lose a prepared commit. A stale ref
    // lock, e.g. an interrupted refresh, must not block the next transfer.
    create(&a.cache.join("refs/mycloud/fetched.lock"), b"")?;
    let a = Station::new(&a.cache, &a.url, "knowledge")?;
    assert!(!a.cache.join("refs/mycloud/fetched.lock").exists());
    assert_eq!(
        a.git(
            &[
                "rev-parse",
                "--verify",
                &format!("refs/mycloud/prepared/{left}")
            ],
            &[]
        )?
        .trim(),
        left
    );
    fs::write(&note, b"changed on B")?;
    let right = b.prepare(&src, Some(&first))?;
    assert!(b.push(&right, None).is_err());
    a.push(&left, Some(&first))?;
    assert!(b.push(&right, Some(&first)).is_err());
    assert_eq!(b.fetch()?.as_deref(), Some(left.as_str()));
    assert!(b.ancestor(&first, &left)?);
    assert!(!b.ancestor(&right, &left)?);
    assert_eq!(b.history(&left)?, [left.clone(), first.clone()]);
    assert_eq!(
        remote
            .git(&["for-each-ref", "--format=%(refname)", "refs/heads/"], &[])?
            .trim(),
        "refs/heads/knowledge"
    );
    // The conditional push must not recreate a branch deleted in flight.
    remote.git(&["update-ref", "-d", "refs/heads/knowledge", &left], &[])?;
    assert!(b.push(&right, Some(&first)).is_err());
    assert!(b.fetch()?.is_none());
    Ok(())
}

#[test]
fn foreign_entries_and_symlinks_never_become_files() -> Checked<()> {
    let dir = tempdir()?;
    let git = station(dir.path(), "cache")?;
    let dest = dir.path().join("dest");
    fs::create_dir(&dest)?;
    let blob = git.git(&["hash-object", "-w", "--stdin"], b"{}")?;
    for (mode, name) in [
        ("100644", "extra.txt"),
        ("120000", "pages.json"),
        ("100755", "points.json"),
        ("100644", "CON.md"),
    ] {
        let entries = format!(
            "100644 blob {0}\tmanifest.json\0{mode} blob {0}\t{name}\0",
            blob.trim()
        );
        let tree = git.git(&["mktree", "-z"], entries.as_bytes())?;
        let commit = git.git(&["commit-tree", tree.trim(), "-m", "untrusted"], &[])?;
        assert!(git.export(commit.trim(), &dest).is_err());
        assert!(dest.read_dir()?.next().is_none());
    }
    assert!(allow("assets/../outside", 0, &mut 0).is_err());
    assert!(allow(r"notes\evil.md", 0, &mut 0).is_err());
    assert!(allow("notes/file.md", u64::MAX, &mut 0).is_err());
    Ok(())
}
