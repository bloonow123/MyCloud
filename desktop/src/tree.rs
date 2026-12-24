//! The tree mutation and its receipt commit together. Only a purge that
//! physically removes images needs a durable plan before touching files.
use crate::files::{Checked, digest, valid_id};
use crate::organize::{self, Extraction, PurgePlan};
use crate::store::{Failure, request_valid};
use crate::workspace::Workspace;
use rusqlite::{Connection, OptionalExtension, Transaction, params};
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
    release: Option<String>,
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

fn insert_page(
    db: &Connection,
    id: &str,
    parent: Option<&str>,
    title: &str,
    text: &str,
) -> Checked<()> {
    let position = append_position(db, parent, id)?;
    db.execute(
        "INSERT INTO notes(id,title,revision,digest,content,parent,position) VALUES(?,?,1,?,?,?,?)",
        params![
            id,
            title.trim(),
            digest(text.as_bytes()),
            text,
            parent,
            position
        ],
    )?;
    db.execute(
        "UPDATE library SET note_count=note_count+1 WHERE singleton=1",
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
        // Receipt housekeeping must not change the action fingerprint or page ID.
        let hash = digest(&serde_json::to_vec(&(
            &self.library,
            &self.request_id,
            self.base,
            &self.action,
        ))?);
        let (action, id) = match &self.action {
            Action::Create { .. } => ("create", format!("n{}", &hash[..32])),
            Action::Rename { id, .. } => ("rename", id.clone()),
            Action::Move { id, .. } => ("move", id.clone()),
            Action::Delete { id, .. } => ("delete", id.clone()),
            Action::Restore { id, .. } => ("restore", id.clone()),
            Action::Extract(_) => ("extract", format!("n{}", &hash[..32])),
            Action::Purge { id, .. } => ("purge", id.clone()),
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
        let current: Option<(Option<String>, String, bool)> = db
            .query_row(
                "SELECT parent,title,deleted_at IS NOT NULL FROM notes WHERE id=?",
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
            (_, None) => return Err("原页面不存在".into()),
            _ => return Err("页面回收状态已变化".into()),
        };
        if let Some(p) = parent
            && (!valid_id(p)
                || !db
                    .prepare("SELECT 1 FROM notes WHERE id=? AND deleted_at IS NULL")?
                    .exists([p])?)
        {
            return Err("目标父页不存在".into());
        }
        if let Some(name) = name
            && db.prepare("SELECT 1 FROM notes WHERE parent IS ? AND title=? AND id<>? AND deleted_at IS NULL")?
                .exists(params![parent, name, id])?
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

    fn prepare<'a>(
        &self,
        ws: &'a Workspace,
        receipt: &TreeReceipt,
        hash: &str,
    ) -> Checked<Transaction<'a>> {
        // Extraction and purge previews read this same connection while the
        // controller holds the only writer lock.
        let tx = ws.db.unchecked_transaction()?;
        let id = &receipt.id;
        self.check_target(ws, id)?;
        let mut pending = None;
        match &self.action {
            Action::Create { parent, title } => {
                insert_page(&tx, id, parent.as_deref(), title, "")?;
            }
            Action::Extract(section) => {
                let prepared = section.prepare(ws, id)?;
                insert_page(&tx, id, Some(&section.id), &section.title, &prepared.child)?;
                section.confirm(&tx, id, prepared)?;
            }
            Action::Purge {
                revision, token, ..
            } => {
                let plan = organize::purge_prepare(ws, id, *revision, token, hash)?;
                if plan.assets.is_empty() {
                    organize::purge(&tx, id, *revision, &plan.assets)?;
                } else {
                    pending = Some(serde_json::to_string(&(self, plan))?);
                }
            }
            Action::Delete { parent, .. } => {
                close_gap(&tx, id)?;
                let pos = append_position(&tx, parent.as_deref(), id)?;
                organize::delete(&tx, id, parent.as_deref(), pos)?;
            }
            Action::Restore { parent, title, .. } => {
                let pos = append_position(&tx, parent.as_deref(), id)?;
                organize::restore(&tx, id, title.trim(), parent.as_deref(), pos)?;
            }
            Action::Rename { title, .. } => {
                tx.execute(
                    "UPDATE notes SET title=? WHERE id=?",
                    params![title.trim(), id],
                )?;
            }
            Action::Move { parent, before, .. } => {
                // Close the old gap first. For same-parent moves the destination
                // position must be read *after* this shift.
                close_gap(&tx, id)?;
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
                    append_position(&tx, parent.as_deref(), id)?
                };
                tx.execute(
                    "UPDATE notes SET parent=?,position=? WHERE id=?",
                    params![parent, pos, id],
                )?;
            }
        }
        if pending.is_none() {
            self.advance(&tx)?;
        }
        tx.execute(
            "INSERT INTO tree_operations(request,fingerprint,action,note,tree_version,pending)
             VALUES(?,?,?,?,?,?)",
            params![
                self.request_id,
                hash,
                receipt.action,
                id,
                receipt.tree_version,
                pending
            ],
        )?;
        Ok(tx)
    }

    fn advance(&self, tx: &Connection) -> Checked<()> {
        if tx.execute(
            "UPDATE library SET tree_version=tree_version+1 WHERE singleton=1 AND tree_version=?",
            [self.base],
        )? != 1
        {
            return Err("页面树已更新，无法提交本次变更".into());
        }
        if let Some(release) = &self.release {
            tx.execute(
                "DELETE FROM tree_operations WHERE request=? AND tree_version<=? AND pending IS NULL",
                params![release,self.base],
            )?;
        }
        Ok(())
    }
}

impl TreeReceipt {
    // All command families use a single logical request namespace.
    fn recorded(&self, ws: &Workspace, hash: &str, pending: bool) -> Checked<bool> {
        let db = &ws.db;
        if db
            .prepare("SELECT 1 FROM point_operations WHERE request=?")?
            .exists([&self.request_id])?
        {
            return Err("操作标识已用于知识点修改".into());
        }
        if db
            .prepare("SELECT 1 FROM note_operations WHERE request=?")?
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
    let pending: Option<String> = ws
        .db
        .query_row(
            "SELECT pending FROM tree_operations WHERE pending IS NOT NULL",
            [],
            |r| r.get(0),
        )
        .optional()?;
    let Some(json) = pending else { return Ok(()) };
    let (request, plan): (Change, PurgePlan) = serde_json::from_str(&json)?;
    let (receipt, hash) = request.identify(ws)?;
    if !receipt.recorded(ws, &hash, true)? {
        return Err("待彻底删除页面的记录无效，已保留现场".into());
    }
    let Action::Purge { id, revision, .. } = &request.action else {
        return Err("彻底删除待办类型不匹配".into());
    };
    request.check_target(ws, id)?;
    organize::remove_images(ws, id, *revision, &hash, &plan)?;
    let tx = ws.db.transaction()?;
    organize::purge(&tx, id, *revision, &plan.assets)?;
    request.advance(&tx)?;
    if tx.execute(
        "UPDATE tree_operations SET pending=NULL WHERE request=? AND pending IS NOT NULL",
        [&request.request_id],
    )? != 1
    {
        return Err("未能确认彻底删除凭据".into());
    }
    tx.commit()?;
    Ok(())
}

impl Workspace {
    pub fn lookup_tree(&mut self, request: &Change) -> Checked<Option<TreeReceipt>> {
        let (receipt, hash) = request.identify(self)?;
        self.reconnect()?;
        self.recover()?;
        if receipt.recorded(self, &hash, false)? {
            return Ok(Some(receipt));
        }
        if self.tree_version()? != request.base {
            return Err("查无凭据且页面树已变化，请核对，不能重试".into());
        }
        Ok(None)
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
        let tx = request
            .prepare(self, &receipt, &hash)
            .map_err(Failure::rejected)?;
        if tx.commit().is_err()
            || (matches!(request.action, Action::Purge { .. }) && recover(self).is_err())
        {
            return self
                .lookup_tree(&request)
                .ok()
                .flatten()
                .ok_or_else(Failure::unknown);
        }
        Ok(receipt)
    }
}
