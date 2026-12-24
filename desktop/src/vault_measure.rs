//! Optional end-to-end sample. Run alone with --ignored --nocapture in release.
//! Generated notes, temporary directories and local bare repositories only.
use super::{
    tests::{Device, publish_and_join},
    *,
};
use base64::{Engine, engine::general_purpose::STANDARD};
use std::{
    process::Command,
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};
use tempfile::tempdir;
use uuid::Uuid;

fn image(db: &rusqlite::Connection) -> Checked<Vec<u8>> {
    let mut bytes: Vec<u8> = db.query_row("SELECT randomblob(102400)", [], |r| r.get(0))?;
    bytes[..6].copy_from_slice(b"GIF89a");
    Ok(bytes)
}

// Bulk-load only fixture data. All measured operations go through the normal
// controller. Scratch is the one page edited on both devices.
fn seed(ws: &mut Workspace) -> Checked<()> {
    let tx = ws.db.transaction()?;
    for i in 1..1000u128 {
        let id = format!("n{i:032x}");
        let anchor = format!("{i:032x}");
        let point = Uuid::from_u128(i * 2).to_string();
        let other = Uuid::from_u128(i * 2 + 1).to_string();
        let mut body = format!("第 {i} 页的范围\n\n[下一条](mc:{point}/{other})\n\n");
        if i % 10 == 1 {
            let data = image(&tx)?;
            let name = format!("{}.gif", digest(&data));
            create(&ws.root.join("assets").join(&name), &data)?;
            tx.execute("INSERT INTO assets(name) VALUES(?)", [&name])?;
            body.push_str(&format!("![图](assets/{name})\n\n"));
        }
        let paragraph = format!(
            "## 样例 {i}\n\n这是一段用于比较备份、恢复和换机的合成笔记。保留格式和段间空白。\n\n"
        );
        body.push_str(&paragraph.repeat(12_000 / paragraph.len()));
        tx.execute(
            "INSERT INTO notes(id,title,revision,digest,position,content) VALUES(?,?,1,?,?,?)",
            params![
                id,
                format!("笔记 {i}"),
                digest(body.as_bytes()),
                i as i64 + 1,
                body
            ],
        )?;
        tx.execute(
            "INSERT INTO anchors VALUES(?,?,'range',0,1,1,'ok')",
            params![anchor, id],
        )?;
        tx.execute(
            "INSERT INTO points VALUES(?,?,'',?,?,NULL),(?,?,'',?,NULL,NULL)",
            params![
                point,
                format!("范围 {i}"),
                id,
                anchor,
                other,
                format!("整篇 {i}"),
                id
            ],
        )?;
        tx.execute(
            "INSERT INTO visits VALUES('page',?,0,1,1001,1,1000),('point',?,0,1,1001,1,1000)",
            params![id, point],
        )?;
    }
    tx.execute(
        "UPDATE library SET note_count=(SELECT count(*) FROM notes)",
        [],
    )?;
    crate::references::rebuild(&tx)?;
    tx.commit()?;
    Ok(())
}

fn edit(device: &Device, seq: u128, add_image: bool) -> Checked<()> {
    current(&device.app, device.id().as_deref(), |ws| {
        let (revision, mut body) = store::document(ws, "scratch")?;
        let mut assets = json!([]);
        if add_image {
            let data = image(&ws.db)?;
            let name = format!("{}.gif", digest(&data));
            body.push_str(&format!("\n\n![新增](assets/{name})\n\n"));
            assets = json!([{"name":name,"data":STANDARD.encode(data)}]);
        } else {
            body.push('字');
        }
        ws.save(serde_json::from_value(
            json!({"library":ws.id,"id":"scratch","base":revision,
            "requestId":Uuid::from_u128(seq).to_string(),"text":body,"assets":assets}),
        )?)
        .unwrap();
        Ok(())
    })
}

fn git(repo: &Path, args: &[&str], trace: Option<&Path>) -> Checked<Vec<u8>> {
    let mut command = Command::new("git");
    for (k, _) in std::env::vars_os() {
        if k.to_string_lossy().to_ascii_uppercase().starts_with("GIT_") {
            command.env_remove(k);
        }
    }
    command
        .current_dir(repo)
        .env("GIT_DIR", repo)
        .env("GIT_ALLOW_PROTOCOL", "file");
    if let Some(file) = trace {
        command.env("GIT_TRACE_PACKFILE", file);
    }
    let out = command
        .args(["-c", "core.hooksPath=/dev/null", "-c", "gc.auto=0"])
        .args(args)
        .output()?;
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    Ok(out.stdout)
}

// Mirror the same heads in two independent probes. Measure real download PACKs,
// not the sum of changed raw blocks or the receiver's post-unpack object files.
fn fetch(root: &Path, probe: &Path, label: &str) -> Checked<()> {
    let trace = probe.join("bytes.pack");
    let previous = if probe.join("FETCH_HEAD").is_file() {
        Some(String::from_utf8(git(
            probe,
            &["rev-parse", "probe"],
            None,
        )?)?)
    } else {
        None
    };
    let remote = root.join("test.git");
    git(
        probe,
        &[
            "fetch",
            "--quiet",
            "--no-tags",
            "--no-auto-maintenance",
            remote.to_str().unwrap(),
            "refs/heads/knowledge:refs/heads/probe",
        ],
        Some(&trace),
    )?;
    let pack = fs::read(&trace)?;
    assert!(pack.starts_with(b"PACK"));
    fs::remove_file(trace)?;
    let blocks = git(
        probe,
        &["ls-tree", "-r", "--name-only", "probe", "--", "chunks"],
        None,
    )?;
    let changed = if let Some(old) = previous {
        git(
            probe,
            &[
                "diff",
                "--name-only",
                "--no-ext-diff",
                old.trim(),
                "probe",
                "--",
                "chunks",
            ],
            None,
        )?
    } else {
        blocks.clone()
    };
    let history = git(
        probe,
        &["pack-objects", "--all", "--stdout", "--no-reuse-delta"],
        None,
    )?;
    eprintln!(
        "{label}: changed_blocks={}/{} fetch_pack={} history_pack={}",
        std::str::from_utf8(&changed)?.lines().count(),
        std::str::from_utf8(&blocks)?.lines().count(),
        pack.len(),
        history.len()
    );
    Ok(())
}

fn measure_backup(a: &Device, automatic: bool) -> Checked<()> {
    let (done, rx) = mpsc::channel::<()>();
    let app = &a.app;
    let id = a.id();
    thread::scope(|scope| -> Checked<()> {
        let probe = scope.spawn(move || {
            let mut max = Duration::ZERO;
            while matches!(
                rx.recv_timeout(Duration::from_millis(1)),
                Err(mpsc::RecvTimeoutError::Timeout)
            ) {
                let start = Instant::now();
                drop(app.active().unwrap());
                max = max.max(start.elapsed());
            }
            max
        });
        let start = Instant::now();
        let result = backup(app, id.as_deref(), automatic);
        let elapsed = start.elapsed();
        done.send(()).unwrap();
        let wait = probe.join().unwrap();
        let status = result?;
        assert!(status.get("warning").is_none(), "{status}");
        eprintln!(
            "published={} backup={elapsed:?} sampled_max_writer_wait={wait:?}",
            status["backedUp"] == true
        );
        Ok(())
    })
}

#[test]
#[ignore = "isolated automatic backup and retention measurements"]
fn automatic_retention() -> Checked<()> {
    let root = tempdir()?;
    let mut a = Device::new(&root.path().join("A"))?;
    a.open_scratch(&folder(root.path(), "sample")?)?;
    current(&a.app, a.id().as_deref(), seed)?;
    a.command(
        json!({"action":"settings","backupMinutes":30,"keepAuto":5,"keepSync":3,
        "cleanup":true,"upload":"exit","uploadMinutes":60}),
        &[],
    )?;
    a.command(json!({"action":"automatic","enabled":true}), &[])?;
    for seq in 0..7 {
        if seq != 1 {
            edit(&a, 1_000_000 + seq, false)?;
        }
        measure_backup(&a, true)?;
    }
    assert_eq!(a.action("backups")?["backups"].as_array().unwrap().len(), 5);
    Ok(())
}

#[test]
#[ignore = "isolated v10 snapshot and Git measurements"]
fn archive_and_handoff() -> Checked<()> {
    let root = tempdir()?;
    let dir = root.path();
    let mut a = Device::new(&dir.join("A"))?;
    a.open_scratch(&folder(dir, "sample")?)?;
    current(&a.app, a.id().as_deref(), seed)?;

    measure_backup(&a, false)?;

    let snap = dir
        .join("sample.backups")
        .read_dir()?
        .next()
        .unwrap()?
        .path();
    let dest = folder(dir, "restored")?;
    let start = Instant::now();
    a.command(json!({"action":"restore"}), &[&snap, &dest])?;
    eprintln!(
        "restore={:?} sqlite_bytes={}",
        start.elapsed(),
        snap.join(archive::DATABASE).metadata()?.len()
    );
    let copy = Workspace::open(&dest.read_dir()?.next().unwrap()?.path(), None)?;
    assert_eq!(copy.pages()?.len(), 1000);
    assert_eq!(archive::content(&copy.db)?, archive::verify(&snap)?.content);
    drop(copy);

    let mut b = publish_and_join(dir, &mut a)?;
    let each = folder(dir, "each.git")?;
    let later = folder(dir, "later.git")?;
    for probe in [&each, &later] {
        git(
            probe,
            &[
                "init",
                "--bare",
                "--quiet",
                "--template=",
                "--object-format=sha1",
                "--initial-branch=unused",
            ],
            None,
        )?;
        fetch(dir, probe, "initial")?;
    }
    for (n, label) in ["small edit", "add image", "small edit after image"]
        .iter()
        .enumerate()
    {
        edit(&a, 10_000 + n as u128, n == 1)?;
        a.action("sync")?;
        fetch(dir, &each, label)?;
    }
    fetch(dir, &later, "skipped three commits")?;
    let start = Instant::now();
    b.receive()?;
    eprintln!("check + protection + apply={:?}", start.elapsed());
    let content = |device: &Device| {
        current(&device.app, device.id().as_deref(), |ws| {
            archive::content(&ws.db)
        })
    };
    assert_eq!(content(&a)?, content(&b)?);
    edit(&b, 11_000, false)?;
    b.action("sync")?;
    fetch(dir, &each, "first edit on other device")?;
    a.receive()?;
    assert_eq!(content(&a)?, content(&b)?);
    Ok(())
}
