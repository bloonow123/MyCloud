use super::*;
use tempfile::tempdir;

impl Station {
    // Model a remote administrator resetting only the disposable test branch.
    pub(crate) fn reset_test_branch(&self, from: &str, to: &str) -> Checked<()> {
        self.git(&["update-ref", &self.reference, oid(to)?, oid(from)?], &[])?;
        Ok(())
    }
}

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
    let live = tempdir()?;
    let ws = crate::workspace::Workspace::with_scratch(live.path(), &[])?;
    let photo = b"GIF89a-example";
    let name = format!("{}.gif", digest(photo));
    create(&live.path().join("assets").join(&name), photo)?;
    ws.db
        .execute("INSERT INTO assets(name) VALUES(?)", [&name])?;
    let write = |src: &Path, text: &str| -> Checked<()> {
        ws.db.execute(
            "UPDATE notes SET content=?, digest=?",
            rusqlite::params![text, digest(text.as_bytes())],
        )?;
        archive::export(&ws, src, &"b".repeat(32))?;
        Ok(())
    };
    let original = "甲\r\n乙\n".repeat(260_000);
    write(&src, &original)?;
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
        fs::read(dest.join(archive::DATABASE))?,
        fs::read(src.join(archive::DATABASE))?
    );
    assert_eq!(fs::read(dest.join("assets").join(name))?, photo);
    assert_eq!(archive::verify(&dest)?, archive::verify(&src)?);
    let listing = b.git(&["ls-tree", "-r", "--name-only", &first], &[])?;
    assert!(listing.contains("chunks/000001.bin"));
    assert!(!listing.contains(archive::DATABASE));
    assert!(b.export(&first, &dest).is_err());
    let second = tempdir()?;
    write(second.path(), "changed on A")?;
    let left = a.prepare(second.path(), Some(&first))?;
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
    let third = tempdir()?;
    write(third.path(), "changed on B")?;
    let right = b.prepare(third.path(), Some(&first))?;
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

    // Restore the parent on the test remote and publish its other child.
    // A must observe this fork on the first fetch without changing the remote.
    remote.git(&["update-ref", "refs/heads/knowledge", &first], &[])?;
    b.push(&right, Some(&first))?;
    assert_eq!(a.fetch()?.as_deref(), Some(right.as_str()));
    assert!(!a.ancestor(&left, &right)?);
    assert_eq!(a.history(&right)?, [right.clone(), first]);
    assert_eq!(a.head()?, Some(right));
    Ok(())
}

#[test]
fn payload_failure_takes_precedence_over_a_broken_input_pipe() -> Checked<()> {
    let dir = tempdir()?;
    let git = station(dir.path(), "cache")?;
    // Single-blob mode exits without consuming stdin. A batch-sized request
    // then fails in the writer even while the reader rejects the bad payload.
    let blob = git.git(&["hash-object", "-w", "--stdin"], b"not a block manifest")?;
    let input = blob.repeat(50_000);
    let error = git.run(
        &git.cache,
        &["cat-file", "blob", blob.trim()],
        input.as_bytes(),
        |output| serde_json::from_reader::<_, Blocks>(output).map_err(|_| INVALID.into()),
    );
    assert_eq!(error.err().unwrap().to_string(), INVALID);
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
        ("120000", "chunks.json"),
        ("100755", "chunks.json"),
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

#[test]
fn numbered_blocks_cover_exact_mebibyte_and_partial_last_block() -> Checked<()> {
    for size in [1, CHUNK as usize, CHUNK as usize + 1, 2 * CHUNK as usize] {
        let bytes = vec![42; size];
        let dir = tempdir()?;
        let file = dir.path().join("db");
        create(&file, &bytes)?;
        let names = split(&file, dir.path(), size as u64, &digest(&bytes))?;
        let blocks: Blocks = serde_json::from_slice(&fs::read(dir.path().join(TRANSPORT))?)?;
        let expected: Vec<_> = bytes.chunks(CHUNK as usize).map(digest).collect();
        assert_eq!(blocks.hashes, expected);
        assert_eq!(names.len(), expected.len() + 1);
        let files: BTreeMap<_, _> = names
            .iter()
            .map(|name| {
                (
                    name.as_str(),
                    ("", dir.path().join(name).metadata().unwrap().len()),
                )
            })
            .collect();
        blocks.validate(&files)?;
        let mut extra = files.clone();
        extra.insert("chunks/999999.bin", ("", 1));
        assert!(blocks.validate(&extra).is_err());
        let mut missing = files;
        missing.remove("chunks/000000.bin");
        assert!(blocks.validate(&missing).is_err());
    }
    for path in [
        "chunks/0.bin",
        "chunks/0000000.bin",
        "chunks/../aa.bin",
        "chunks/000000.bin/extra",
        "mycloud.sqlite3",
    ] {
        assert!(allow(path, 1, &mut 0).is_err());
    }
    Ok(())
}

#[test]
fn transport_rejects_corrupted_chunks_and_substituted_manifest_before_opening() -> Checked<()> {
    let dir = tempdir()?;
    let git = station(dir.path(), "cache")?;
    let live = tempdir()?;
    let ws = crate::workspace::Workspace::with_scratch(live.path(), &[])?;
    let data = "abcdefghijklmnop".repeat(150_000);
    ws.db.execute(
        "UPDATE notes SET content=?, digest=?",
        rusqlite::params![data, digest(data.as_bytes())],
    )?;
    let src = tempdir()?;
    archive::export(&ws, src.path(), &ws.id)?;
    let good = git.prepare(src.path(), None)?;
    let root = git.git(&["ls-tree", "-z", &good], &[])?;
    let transport = git.git(&["show", &format!("{good}:{TRANSPORT}")], &[])?;
    let manifest = git.git(&["show", &format!("{good}:{}", archive::MANIFEST)], &[])?;
    let a = git.git(&["rev-parse", &format!("{good}:chunks/000000.bin")], &[])?;
    let b = git.git(&["rev-parse", &format!("{good}:chunks/000001.bin")], &[])?;
    assert_ne!(a, b);
    for issue in ["wrong-protocol", "swapped", "different-file"] {
        let (name, bytes) = match issue {
            "different-file" => {
                let mut m: serde_json::Value = serde_json::from_str(&manifest)?;
                m["sha256"] = "f".repeat(64).into();
                (archive::MANIFEST, serde_json::to_vec(&m)?)
            }
            "swapped" => {
                let mut m: Blocks = serde_json::from_str(&transport)?;
                m.hashes.swap(0, 1);
                (TRANSPORT, serde_json::to_vec(&m)?)
            }
            _ => {
                let mut m: Blocks = serde_json::from_str(&transport)?;
                m.format += 1;
                (TRANSPORT, serde_json::to_vec(&m)?)
            }
        };
        let id = git.git(&["hash-object", "-w", "--stdin"], &bytes)?;
        let old = git.git(&["rev-parse", &format!("{good}:{name}")], &[])?;
        let entries = root.replace(old.trim(), id.trim());
        let tree = git.git(&["mktree", "-z"], entries.as_bytes())?;
        let broken = git.git(&["commit-tree", tree.trim(), "-m", "broken"], &[])?;
        let dest = tempdir()?;
        assert!(git.export(broken.trim(), dest.path()).is_err(), "{issue}");
    }
    Ok(())
}
