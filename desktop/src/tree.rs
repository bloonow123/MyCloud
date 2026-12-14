//! Tree commands change the logical hierarchy, never existing Markdown files.
use crate::files::{Checked, checked, create, digest, read_file, sync_dir, valid_id};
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

fn append_position(db: &Connection, parent: &Option<String>, id: &str) -> Checked<i64> {
    Ok(db.query_row(
        "SELECT count(*) + 1 FROM notes WHERE parent IS ? AND id<>?",
        params![parent, id],
        |r| r.get(0),
    )?)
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
        let current: Option<(Option<String>, String)> = db
            .query_row("SELECT parent,title FROM notes WHERE id=?", [id], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .optional()?;
        let (parent, name) = match (&self.action, &current) {
            (Action::Create { parent, title }, None) => (parent, checked_title(title)?),
            (Action::Create { .. }, Some(_)) => return Err("新页面标识已被占用".into()),
            (Action::Rename { title, .. }, Some((parent, _))) => (parent, checked_title(title)?),
            (Action::Move { parent, .. }, Some((_, name))) => (parent, name.as_str()),
            (_, None) => return Err("原页面不存在".into()),
        };
        if let Some(p) = parent
            && (!valid_id(p) || !db.prepare("SELECT 1 FROM notes WHERE id=?")?.exists([p])?)
        {
            return Err("目标父页不存在".into());
        }
        if db
            .prepare("SELECT 1 FROM notes WHERE parent IS ? AND title=? AND id<>?")?
            .exists(params![parent, name, id])?
        {
            return Err("同一层级已存在同名页面".into());
        }
        if let Action::Move { before, .. } = &self.action {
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
            if let Some(target) = before
                && (target == id
                    || !valid_id(target)
                    || !db
                        .prepare("SELECT 1 FROM notes WHERE id=? AND parent IS ?")?
                        .exists(params![target, parent])?)
            {
                return Err("目标位置不属于该层级".into());
            }
        }
        Ok(())
    }

    fn apply(&self, tx: &rusqlite::Transaction<'_>, id: &str) -> Checked<()> {
        match &self.action {
            Action::Create { parent, title } => {
                let pos = append_position(tx, parent, id)?;
                tx.execute(
                    "INSERT INTO notes(id,title,revision,digest,parent,position)
                     VALUES(?,?,1,?,?,?)",
                    params![id, title.trim(), digest(b""), parent, pos],
                )?;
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
                tx.execute(
                    "UPDATE notes SET position=position-1
                    WHERE parent IS (SELECT parent FROM notes WHERE id=?1)
                    AND position>(SELECT position FROM notes WHERE id=?1)",
                    [id],
                )?;
                let pos = if let Some(target) = before {
                    let pos: i64 =
                        tx.query_row("SELECT position FROM notes WHERE id=?", [target], |r| {
                            r.get(0)
                        })?;
                    tx.execute(
                        "UPDATE notes SET position=position+1
                         WHERE parent IS ? AND position>=? AND id<>?",
                        params![parent, pos, id],
                    )?;
                    pos
                } else {
                    append_position(tx, parent, id)?
                };
                tx.execute(
                    "UPDATE notes SET parent=?,position=? WHERE id=?",
                    params![parent, pos, id],
                )?;
            }
        }
        if tx.execute(
            "UPDATE library SET tree_version=tree_version+1 WHERE singleton=1 AND tree_version=?",
            [self.base],
        )? != 1
        {
            return Err("页面树已更新，无法提交本次变更".into());
        }
        Ok(())
    }

    fn commit(&self, ws: &mut Workspace, receipt: &TreeReceipt, hash: &str) -> Checked<()> {
        let pending = matches!(self.action, Action::Create { .. })
            .then(|| serde_json::to_string(self))
            .transpose()?;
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
    // Both command families use a single logical request namespace.
    fn recorded(&self, db: &Connection, hash: &str, pending: bool) -> Checked<bool> {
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
    let json: Option<String> = ws
        .db
        .query_row(
            "SELECT pending FROM tree_operations WHERE pending IS NOT NULL",
            [],
            |r| r.get(0),
        )
        .optional()?;
    let Some(json) = json else { return Ok(()) };
    let request: Change = serde_json::from_str(&json)?;
    let (receipt, hash) = request.identify(ws)?;
    if !matches!(request.action, Action::Create { .. }) || !receipt.recorded(&ws.db, &hash, true)? {
        return Err("待创建页面的记录无效，已保留现场".into());
    }
    request.check_target(ws, &receipt.id)?;
    let notes = ws.root.join("notes");
    let target = notes.join(format!("{}.md", receipt.id));
    // The intent determines all bytes of a new empty document. create_new
    // never replaces another file. A nonempty third version blocks recovery.
    if !checked(&target, false)? {
        create(&target, b"")?;
    }
    sync_dir(&notes)?;
    read_file(&target, 0)?;
    let tx = ws.db.transaction()?;
    request.apply(&tx, &receipt.id)?;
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
        Ok(receipt.recorded(&self.db, &hash, false)?.then_some(receipt))
    }

    pub fn change_tree(&mut self, request: Change) -> Result<TreeReceipt, Failure> {
        let (receipt, hash) = request.identify(self).map_err(Failure::rejected)?;
        self.recover().map_err(|_| Failure::unknown())?;
        if receipt
            .recorded(&self.db, &hash, false)
            .map_err(Failure::rejected)?
        {
            return Ok(receipt);
        }
        request
            .check_target(self, &receipt.id)
            .map_err(Failure::rejected)?;
        if matches!(request.action, Action::Create { .. }) {
            let target = self.root.join("notes").join(format!("{}.md", receipt.id));
            if checked(&target, false).map_err(Failure::rejected)? {
                return Err(Failure::rejected("新页面路径已被占用".into()));
            }
        }
        if request.commit(self, &receipt, &hash).is_err() {
            return self
                .lookup_tree(&request)
                .ok()
                .flatten()
                .ok_or_else(Failure::unknown);
        }
        Ok(receipt)
    }
}
