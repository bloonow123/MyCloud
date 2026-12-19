//! Tree commands share one version and receipt stream. Only section extraction
//! publishes a new version of an existing Markdown file.
use crate::files::{Checked, checked, create, digest, read_file, sync_dir, valid_id};
use crate::organize::{self, Extraction, Plan, PurgePlan};
use crate::store::{Failure, request_valid};
use crate::workspace::Workspace;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Deserializer, Serialize};

#[cfg(test)]
#[path = "tree_tests.rs"]
mod tests;

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Change {
    pub library: String,
    request_id: String,
    base: i64,
    #[serde(flatten)]
    action: Action,
}

// Null deliberately means root / append. Omitted fields are not instructions.
fn nullable_id<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    Option::deserialize(d)
}

#[derive(Deserialize, Serialize)]
#[serde(tag = "action", rename_all = "lowercase", deny_unknown_fields)]
enum Action {
    Create {
        title: String,
        #[serde(deserialize_with = "nullable_id")]
        parent: Option<String>,
    },
    Rename {
        id: String,
        title: String,
    },
    Move {
        id: String,
        #[serde(deserialize_with = "nullable_id")]
        parent: Option<String>,
        #[serde(deserialize_with = "nullable_id")]
        before: Option<String>,
    },
    Delete {
        id: String,
        revision: i64,
        token: String,
        #[serde(deserialize_with = "nullable_id")]
        parent: Option<String>,
    },
    Restore {
        id: String,
        title: String,
        #[serde(deserialize_with = "nullable_id")]
        parent: Option<String>,
    },
    Extract(Extraction),
    Purge {
        id: String,
        revision: i64,
        token: String,
    },
    Island {
        id: String,
        pinned: bool,
    },
}

#[derive(Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TreeReceipt {
    library: String,
    request_id: String,
    action: &'static str,
    id: String,
    tree_version: i64,
}

fn checked_title(value: &str) -> Checked<&str> {
    let trimmed = value.trim();
    if trimmed.is_empty() || trimmed.chars().count() > 120 || trimmed.chars().any(char::is_control)
    {
        return Err("页面标题需为 1 至 120 个可显示字符".into());
    }
    Ok(trimmed)
}

fn append_position(db: &Connection, parent: Option<&str>, id: &str) -> Checked<i64> {
    Ok(db.query_row(
        "SELECT count(*) + 1 FROM notes WHERE parent IS ? AND id<>? AND deleted_at IS NULL",
        params![parent, id],
        |r| r.get(0),
    )?)
}

fn close_gap(db: &Connection, id: &str) -> Checked<()> {
    db.execute(
        "UPDATE notes SET position=position-1
        WHERE parent IS (SELECT parent FROM notes WHERE id=?1)
        AND position>(SELECT position FROM notes WHERE id=?1)
        AND deleted_at IS NULL",
        [id],
    )?;
    Ok(())
}

fn normalize_islands(tx: &Connection) -> Checked<()> {
    if tx.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))? < 7 {
        return Ok(());
    }
    tx.execute(
        "DELETE FROM map_islands WHERE note IN (
            SELECT n.id FROM notes n
            JOIN notes p ON p.id=n.parent
            WHERE n.deleted_at IS NULL AND p.parent IS NOT NULL
        )",
        [],
    )?;
    tx.execute(
        "INSERT OR IGNORE INTO map_islands(note)
         SELECT n.parent FROM map_islands m
         JOIN notes n ON n.id=m.note
         WHERE n.deleted_at IS NULL AND n.parent IS NOT NULL",
        [],
    )?;
    Ok(())
}

impl Change {
    fn identify(&self, ws: &Workspace) -> Checked<(TreeReceipt, String)> {
        if self.library != ws.id
            || !request_valid(&self.request_id)
            || !(1..9_007_199_254_740_991).contains(&self.base)
        {
            return Err("知识库、树版本或操作标识无效".into());
        }
        let hash = digest(&serde_json::to_vec(self)?);
        let (action, id) = match &self.action {
            Action::Create { .. } => ("create", format!("n{}", &hash[..32])),
            Action::Rename { id, .. } => ("rename", id.clone()),
            Action::Move { id, .. } => ("move", id.clone()),
            Action::Delete { id, .. } => ("delete", id.clone()),
            Action::Restore { id, .. } => ("restore", id.clone()),
            Action::Extract(_) => ("extract", format!("n{}", &hash[..32])),
            Action::Purge { id, .. } => ("purge", id.clone()),
            Action::Island { id, .. } => ("island", id.clone()),
        };
        if !valid_id(&id) {
            return Err("页面标识无效".into());
        }
        Ok((
            TreeReceipt {
                library: self.library.clone(),
                request_id: self.request_id.clone(),
                action,
                id,
                tree_version: self.base + 1,
            },
            hash,
        ))
    }

    // A late replay is resolved from the original receipt before checking the
    // current tree version. Here we only validate genuinely new work or an intent.
    fn check_target(&self, ws: &Workspace, id: &str) -> Checked<()> {
        if ws.tree_version()? != self.base {
            return Err("页面树已更新，请刷新后重新操作".into());
        }
        let db = &ws.db;
        // A v3 pending create must be completed before the v4 migration.
        let legacy = ws.version < 4;
        let current: Option<(Option<String>, String, bool)> = db
            .query_row(
                if legacy {
                    "SELECT parent,title,0 FROM notes WHERE id=?"
                } else {
                    "SELECT parent,title,deleted_at IS NOT NULL FROM notes WHERE id=?"
                },
                [id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        let (parent, name) = match (&self.action, &current) {
            (Action::Create { parent, title }, None)
            | (Action::Restore { parent, title, .. }, Some((_, _, true)))
            | (Action::Rename { title, .. }, Some((parent, _, false))) => {
                (parent.as_deref(), Some(checked_title(title)?))
            }
            (Action::Extract(section), None) => (
                Some(section.id.as_str()),
                Some(checked_title(&section.title)?),
            ),
            (Action::Create { .. } | Action::Extract(_), Some(_)) => {
                return Err("新页面标识已被占用".into());
            }
            (Action::Move { parent, .. }, Some((_, name, false))) => {
                (parent.as_deref(), Some(name.as_str()))
            }
            (Action::Delete { parent, .. }, Some((_, _, false))) => (parent.as_deref(), None),
            (Action::Purge { .. }, Some((_, _, true))) => (None, None),
            (Action::Island { .. }, Some((parent, _, false))) => {
                if let Some(p) = parent
                    && !db
                        .prepare("SELECT 1 FROM notes WHERE id=? AND parent IS NULL AND deleted_at IS NULL")?
                        .exists([p])?
                {
                    return Err("只有根页面和二级页面可以在云图中创建独立岛屿".into());
                }
                (None, None)
            }
            (_, None) => return Err("原页面不存在".into()),
            _ => return Err("页面回收状态已变化".into()),
        };
        if matches!(self.action, Action::Create { .. } | Action::Extract(_))
            && ws.version >= 6
            && db
                .prepare("SELECT 1 FROM purged_notes WHERE id=?")?
                .exists([id])?
        {
            return Err("新页面标识已被占用".into());
        }
        if let Some(p) = parent
            && (!valid_id(p)
                || !db
                    .prepare(if legacy {
                        "SELECT 1 FROM notes WHERE id=?"
                    } else {
                        "SELECT 1 FROM notes WHERE id=? AND deleted_at IS NULL"
                    })?
                    .exists([p])?)
        {
            return Err("目标父页不存在".into());
        }
        let conflict = if legacy {
            "SELECT 1 FROM notes WHERE parent IS ? AND title=? AND id<>?"
        } else {
            "SELECT 1 FROM notes WHERE parent IS ? AND title=? AND id<>? AND deleted_at IS NULL"
        };
        if let Some(name) = name
            && db.prepare(conflict)?.exists(params![parent, name, id])?
        {
            return Err("同一层级已存在同名页面".into());
        }
        if matches!(self.action, Action::Move { .. } | Action::Delete { .. }) {
            if db
                .prepare(
                    "WITH RECURSIVE ancestors(id) AS (
                    VALUES(?) UNION SELECT parent FROM notes JOIN ancestors a ON notes.id=a.id
                ) SELECT 1 FROM ancestors WHERE id=?",
                )?
                .exists(params![parent, id])?
            {
                return Err("不能移动到自身或子页面下".into());
            }
            if let Action::Move {
                before: Some(target),
                ..
            } = &self.action
                && (target == id
                    || !valid_id(target)
                    || !db
                        .prepare(
                            "SELECT 1 FROM notes WHERE id=? AND parent IS ? AND deleted_at IS NULL",
                        )?
                        .exists(params![target, parent])?)
            {
                return Err("目标位置不属于该层级".into());
            }
        }
        match &self.action {
            Action::Delete {
                revision, token, ..
            } => organize::check_deletion(ws, id, *revision, token, parent),
            Action::Restore { .. } => organize::check_restore(ws, id),
            _ => Ok(()),
        }
    }

    fn apply(&self, tx: &rusqlite::Transaction<'_>, id: &str) -> Checked<()> {
        match &self.action {
            Action::Create { .. } | Action::Extract(_) => {
                return Err("建页必须先登记并发布原文".into());
            }
            Action::Purge { .. } => {
                return Err("彻底删除必须先登记并清理文件".into());
            }
            Action::Delete { parent, .. } => {
                close_gap(tx, id)?;
                let pos = append_position(tx, parent.as_deref(), id)?;
                organize::delete(tx, id, parent.as_deref(), pos)?;
                normalize_islands(tx)?;
            }
            Action::Restore { parent, title, .. } => {
                let pos = append_position(tx, parent.as_deref(), id)?;
                organize::restore(tx, id, title.trim(), parent.as_deref(), pos)?;
                normalize_islands(tx)?;
            }
            Action::Rename { title, .. } => {
                tx.execute(
                    "UPDATE notes SET title=? WHERE id=?",
                    params![title.trim(), id],
                )?;
            }
            Action::Island { pinned, .. } => {
                if *pinned {
                    tx.execute("INSERT OR IGNORE INTO map_islands(note) VALUES(?)", [id])?;
                } else {
                    tx.execute("DELETE FROM map_islands WHERE note=?", [id])?;
                    tx.execute(
                        "DELETE FROM map_islands WHERE note IN (SELECT id FROM notes WHERE parent=? AND deleted_at IS NULL)",
                        [id],
                    )?;
                }
                normalize_islands(tx)?;
            }
            Action::Move { parent, before, .. } => {
                // Close the old gap first. For same-parent moves the destination
                // position must be read *after* this shift.
                close_gap(tx, id)?;
                let pos = if let Some(target) = before {
                    let pos: i64 =
                        tx.query_row("SELECT position FROM notes WHERE id=?", [target], |r| {
                            r.get(0)
                        })?;
                    tx.execute(
                        "UPDATE notes SET position=position+1
                         WHERE parent IS ? AND position>=? AND id<>? AND deleted_at IS NULL",
                        params![parent, pos, id],
                    )?;
                    pos
                } else {
                    append_position(tx, parent.as_deref(), id)?
                };
                tx.execute(
                    "UPDATE notes SET parent=?,position=? WHERE id=?",
                    params![parent, pos, id],
                )?;
                normalize_islands(tx)?;
            }
        }
        self.advance(tx)
    }

    fn advance(&self, tx: &Connection) -> Checked<()> {
        if tx.execute(
            "UPDATE library SET tree_version=tree_version+1 WHERE singleton=1 AND tree_version=?",
            [self.base],
        )? != 1
        {
            return Err("页面树已更新，无法提交本次变更".into());
        }
        Ok(())
    }

    fn prepare(
        &self,
        ws: &Workspace,
        receipt: &TreeReceipt,
        hash: &str,
    ) -> Checked<Option<String>> {
        if let Action::Purge {
            id,
            revision,
            token,
        } = &self.action
        {
            let plan = organize::purge_prepare(ws, id, *revision, token, hash)?;
            return Ok(Some(serde_json::to_string(&(self, plan))?));
        }
        if !matches!(self.action, Action::Create { .. } | Action::Extract(_)) {
            return Ok(None);
        }
        let target = ws.root.join("notes").join(format!("{}.md", receipt.id));
        if checked(&target, false)? {
            return Err("新页面路径已被占用".into());
        }
        if let Action::Extract(section) = &self.action {
            let plan = section.prepare(ws, &receipt.id, hash)?;
            return Ok(Some(serde_json::to_string(&(self, plan))?));
        }
        Ok(Some(serde_json::to_string(self)?))
    }

    fn commit(
        &self,
        ws: &mut Workspace,
        receipt: &TreeReceipt,
        hash: &str,
        pending: Option<String>,
    ) -> Checked<()> {
        let tx = ws.db.transaction()?;
        if pending.is_none() {
            self.apply(&tx, &receipt.id)?;
        }
        tx.execute(
            "INSERT INTO tree_operations(request,fingerprint,action,note,tree_version,pending)
            VALUES(?,?,?,?,?,?)",
            params![
                self.request_id,
                hash,
                receipt.action,
                receipt.id,
                receipt.tree_version,
                pending
            ],
        )?;
        tx.commit()?;
        if pending.is_some() {
            recover(ws)?;
        }
        Ok(())
    }
}

impl TreeReceipt {
    // All command families use a single logical request namespace.
    fn recorded(&self, ws: &Workspace, hash: &str, pending: bool) -> Checked<bool> {
        let db = &ws.db;
        if ws.version >= 4
            && db
                .prepare("SELECT 1 FROM point_operations WHERE request=?")?
                .exists([&self.request_id])?
        {
            return Err("操作标识已用于知识点修改".into());
        }
        if db
            .prepare("SELECT 1 FROM operations WHERE request=?")?
            .exists([&self.request_id])?
        {
            return Err("操作标识已用于正文保存".into());
        }
        let matches = db
            .query_row(
                "SELECT fingerprint=? AND action=? AND note=? AND tree_version=?
                AND (pending IS NOT NULL)=? FROM tree_operations WHERE request=?",
                params![
                    hash,
                    self.action,
                    self.id,
                    self.tree_version,
                    pending,
                    self.request_id
                ],
                |r| r.get::<_, bool>(0),
            )
            .optional()?;
        match matches {
            None => Ok(false),
            Some(true) => Ok(true),
            Some(false) => Err("相同标识的页面操作与原请求不一致".into()),
        }
    }
}

pub(crate) fn recover(ws: &mut Workspace) -> Checked<()> {
    let row: Option<(String, String)> = ws
        .db
        .query_row(
            "SELECT action,pending FROM tree_operations WHERE pending IS NOT NULL",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((action, json)) = row else {
        return Ok(());
    };
    if ws.version >= 6 && action == "purge" {
        let (request, plan): (Change, PurgePlan) = serde_json::from_str(&json)?;
        let (receipt, hash) = request.identify(ws)?;
        if !receipt.recorded(ws, &hash, true)? {
            return Err("待彻底删除页面的记录无效，已保留现场".into());
        }
        request.check_target(ws, &receipt.id)?;
        let Action::Purge { id, revision, .. } = &request.action else {
            return Err("彻底删除待办类型不匹配".into());
        };
        return organize::purge_execute(
            ws,
            id,
            *revision,
            &hash,
            plan,
            &request.request_id,
            request.base,
        );
    }
    let (request, plan): (Change, Option<Plan>) = if ws.version >= 4 && action == "extract" {
        let (request, plan) = serde_json::from_str(&json)?;
        (request, Some(plan))
    } else {
        (serde_json::from_str(&json)?, None)
    };
    let (receipt, hash) = request.identify(ws)?;
    if !receipt.recorded(ws, &hash, true)? {
        return Err("待创建页面的记录无效，已保留现场".into());
    }
    request.check_target(ws, &receipt.id)?;
    let (parent, title, child_digest, extraction) = match (&request.action, plan) {
        (Action::Create { parent, title }, None) => {
            let notes = ws.root.join("notes");
            let target = notes.join(format!("{}.md", receipt.id));
            // create_new never replaces another file. A third version stops recovery.
            if !checked(&target, false)? {
                create(&target, b"")?;
            }
            sync_dir(&notes)?;
            read_file(&target, 0)?;
            (parent.as_deref(), title, digest(b""), None)
        }
        (Action::Extract(section), Some(plan)) => {
            let published = section.publish(ws, &receipt.id, &hash, plan)?;
            (
                Some(section.id.as_str()),
                &section.title,
                digest(published.child.as_bytes()),
                Some((section, published)),
            )
        }
        _ => return Err("建页待办类型不匹配".into()),
    };
    let tx = ws.db.transaction()?;
    let pos: i64 = if ws.version < 4 {
        tx.query_row(
            "SELECT count(*)+1 FROM notes WHERE parent IS ?",
            [parent],
            |r| r.get(0),
        )?
    } else {
        append_position(&tx, parent, &receipt.id)?
    };
    tx.execute(
        "INSERT INTO notes(id,title,revision,digest,parent,position) VALUES(?,?,1,?,?,?)",
        params![receipt.id, title.trim(), child_digest, parent, pos],
    )?;
    if let Some((section, published)) = extraction {
        section.confirm(&tx, &receipt.id, published)?;
    }
    request.advance(&tx)?;
    if tx.execute(
        "UPDATE tree_operations SET pending=NULL WHERE request=? AND pending IS NOT NULL",
        [&request.request_id],
    )? != 1
    {
        return Err("未能确认页面创建凭据".into());
    }
    tx.commit()?;
    Ok(())
}

impl Workspace {
    pub fn lookup_tree(&mut self, request: &Change) -> Checked<Option<TreeReceipt>> {
        let (receipt, hash) = request.identify(self)?;
        self.reconnect()?;
        self.recover()?;
        Ok(receipt.recorded(self, &hash, false)?.then_some(receipt))
    }

    pub fn change_tree(&mut self, request: Change) -> Result<TreeReceipt, Failure> {
        let (receipt, hash) = request.identify(self).map_err(Failure::rejected)?;
        self.recover().map_err(|_| Failure::unknown())?;
        if receipt
            .recorded(self, &hash, false)
            .map_err(Failure::rejected)?
        {
            return Ok(receipt);
        }
        request
            .check_target(self, &receipt.id)
            .map_err(Failure::rejected)?;
        let pending = request
            .prepare(self, &receipt, &hash)
            .map_err(Failure::rejected)?;
        if request.commit(self, &receipt, &hash, pending).is_err() {
            return self
                .lookup_tree(&request)
                .ok()
                .flatten()
                .ok_or_else(Failure::unknown);
        }
        Ok(receipt)
    }
}
