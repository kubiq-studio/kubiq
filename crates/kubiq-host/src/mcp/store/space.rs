//! The object stores as a space reaches them.
//!
//! A space gets only the connections that the user selected for it, each with the definition that it
//! had then ([`crate::data::agent::AgentData::only`]). A change asks the user in the window of the space
//! and runs in the call itself. An agent never comes through here.

use std::fs::{DirBuilder, File};
use std::io::{Read, copy};
use std::path::{Path, PathBuf};

use kubiq_proto::ids::ProjectId;
use kubiq_proto::store::{ObjRef, StoreConnection};
use serde_json::{Value, json};

use super::confirm::Change;
use super::{AgentFacts, StoreReach, Who, failure_text, toon_of};
use crate::data::agent::definition;
use crate::mcp::space_user::{Pickable, SpaceUser, Step, one_line};

/// The largest file of one upload. A copy of it waits while the user reads the dialog.
pub const UPLOAD_CAP: u64 = 256 << 20;

/// The id of a connection in the list that the user selects from. A changed definition is another
/// entry, so the user selects again.
pub(crate) fn instance_id(project: ProjectId, conn: &StoreConnection) -> String {
    format!("{}#{}", conn.id, definition(project, conn))
}

/// Where a connection leads, for the user alone. The parameters hold no secret.
pub(crate) fn address(conn: &StoreConnection) -> String {
    let params = conn.params.iter();
    let mut parts: Vec<String> = params
        .map(|(key, value)| format!("{key}={value}"))
        .collect();
    if !conn.auth.is_empty() {
        parts.push(format!("sign-in {}", conn.auth));
    }
    one_line(&parts.join(", "))
}

/// `reach` for one call: whole for an agent. For a space it holds only the connections that the user
/// selected, and the first call opens the dialog.
pub(super) fn scoped(
    facts: &AgentFacts,
    who: &Who,
    reach: &StoreReach,
) -> Result<Option<StoreReach>, String> {
    let Some(user) = &facts.space_user else {
        return Ok(None);
    };
    let ids = user.selected(Pickable::Store)?;
    let mut these = reach.data.connections(who.project);
    these.retain(|conn| ids.contains(&instance_id(who.project, conn)));
    Ok(Some(StoreReach {
        data: reach.data.only(these),
        space: Some(user.clone()),
        ..reach.clone()
    }))
}

/// A change of a space.
pub(super) enum Act {
    Make(ObjRef),
    Do(Change),
}

/// Ask the user, and do exactly what the dialog showed.
pub(super) fn confirmed(
    user: &SpaceUser,
    who: &Who,
    reach: &StoreReach,
    conn: &StoreConnection,
    act: Act,
) -> Result<Value, String> {
    // The script can write the file while the dialog is open, so the upload takes a copy.
    let frozen = match &act {
        Act::Do(Change::Upload { src, .. }) => Some(Frozen::of(&who.path, src)?),
        _ => None,
    };
    let at = |at: &ObjRef| one_line(&format!("{} / {}", at.root, at.key));
    let (title, what) = match &act {
        Act::Make(new) => ("Make a folder in a store", format!("Folder: {}\n", at(new))),
        Act::Do(Change::Upload { at: to, src, .. }) => (
            "Upload a file to a store",
            format!(
                "File: {}\nSize: {} bytes\nTo: {}\nReplaces the object there.\n",
                one_line(src),
                frozen.as_ref().map_or(0, |f| f.size),
                at(to)
            ),
        ),
        Act::Do(Change::Copy { from, to }) => (
            "Copy an object in a store",
            format!(
                "From: {}\nTo: {}\nReplaces the object there.\n",
                at(from),
                at(to)
            ),
        ),
        Act::Do(Change::Delete { at: all }) => {
            let mut text = format!("Objects to delete: {}\n", all.len());
            for one in all {
                text.push_str(&format!("{}\n", at(one)));
            }
            ("Delete objects in a store", text)
        }
    };
    user.confirm(Step {
        title: title.into(),
        body: format!(
            "Connection: {}\nStore: {}, {}\n\n{what}",
            one_line(&conn.name),
            conn.driver,
            address(conn)
        ),
        runs: false,
    })?;
    let (project, path) = (who.project, who.path.as_path());
    let done = match act {
        Act::Make(new) => reach.data.mkdir(project, path, conn.id, new),
        Act::Do(Change::Copy { from, to }) => reach.data.copy(project, path, conn.id, from, to),
        Act::Do(Change::Delete { at }) => reach.data.delete(project, path, conn.id, at),
        Act::Do(Change::Upload { at, .. }) => {
            let copy = frozen.as_ref().ok_or("the file is gone")?;
            reach
                .data
                .upload(project, &copy.folder, conn.id, at, Frozen::NAME.into())
        }
    };
    done.map_err(|failure| failure_text(&failure))?;
    toon_of(&json!({"connection": conn.name, "done": true}))
}

/// A copy of a file of the project that nobody else changes. It goes with this value.
struct Frozen {
    folder: PathBuf,
    size: u64,
}

impl Frozen {
    const NAME: &str = "upload";

    fn of(project: &Path, src: &str) -> Result<Frozen, String> {
        let unreadable = |_| format!("'{src}' cannot be read");
        // Never through a link that leaves the project, also one made after the call began.
        let source = crate::files::path::resolve(project, src)
            .map_err(|_| format!("'{src}' cannot be read"))?;
        // Before the open too, because the open of a pipe waits for its other end.
        if !std::fs::metadata(&source).map_err(unreadable)?.is_file() {
            return Err(format!("'{src}' is not a file"));
        }
        let mut open = File::options();
        open.read(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::custom_flags(&mut open, libc::O_NONBLOCK);
        let from = open.open(&source).map_err(unreadable)?;
        if !from.metadata().map_err(unreadable)?.is_file() {
            return Err(format!("'{src}' is not a file"));
        }
        let name = format!("kubiq-store-{}", kubiq_proto::ids::AskId::generate());
        let folder = std::env::temp_dir().join(name);
        let mut builder = DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        let failed = |_| "a copy of the file cannot be made".to_string();
        builder.create(&folder).map_err(failed)?;
        // From here, the folder goes with the value.
        let mut frozen = Frozen { folder, size: 0 };
        let mut to = File::create(frozen.folder.join(Self::NAME)).map_err(failed)?;
        frozen.size = copy(&mut from.take(UPLOAD_CAP + 1), &mut to).map_err(failed)?;
        if frozen.size > UPLOAD_CAP {
            return Err(format!(
                "'{src}' is larger than {} MiB, the most for one upload",
                UPLOAD_CAP >> 20
            ));
        }
        Ok(frozen)
    }
}

impl Drop for Frozen {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}
