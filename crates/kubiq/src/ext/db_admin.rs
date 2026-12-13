//! The database admin container (`D265`): the rows of the explorer's Admin group under an advanced
//! PostgreSQL connection, and the right-click entries an edition adds to such a connection's rows.
//!
//! **The base consumes it first.** Its own Admin rows — Activity, Roles, Tablespaces, Settings —
//! are the four seeded entries of [`ids::DB_ADMIN_GROUP`]; an edition's rows follow them. The menu
//! group [`ids::DB_ADMIN_MENU`] is empty in the base, whose own entries are `DbAction` variants; an
//! edition's follow them, after a separator. An entry's `open` does what a press does, usually
//! opening a panel ([`crate::ext::panel`] for an edition's).
//!
//! The order is resolved **once** and cached for the process, never walked in a draw path.

use std::sync::OnceLock;

use gpui::{Context, Window};
use gpui_component::{Icon, IconName};
use kubiq_proto::db::TableRef;
use kubiq_proto::ids::{DbConnId, ProjectId};

use super::{Registry, SlotId, Slotted, ids};
use crate::app::AppState;
use crate::state::db::tree::DbMenuRow;

/// The two groups, in draw order.
pub const GROUPS: &[SlotId] = &[ids::DB_ADMIN_GROUP, ids::DB_ADMIN_MENU];

/// Where an entry is drawn.
#[derive(Clone, Copy)]
pub enum DbAdminPlace {
    /// A row of the Admin group.
    Group,
    /// A right-click entry on every row of an advanced connection the predicate accepts.
    Menu(fn(DbMenuRow) -> bool),
}

/// What an entry acts on: the row it was opened from.
#[derive(Clone, Debug)]
pub struct DbAdminTarget {
    /// The project on screen. `None` when the window shows none: the base's own rows still open
    /// their panels, and an entry that needs a project does nothing.
    pub project: Option<ProjectId>,
    pub conn: DbConnId,
    /// The row's label.
    pub label: String,
    /// The database the row sits in. `None` for a connection or an Admin row.
    pub database: Option<String>,
    /// The table or view the row is. `None` for any other row.
    pub table: Option<TableRef>,
}

/// One entry.
pub struct DbAdminSpec {
    pub id: SlotId,
    pub label: &'static str,
    /// The Admin row's mark. Unused for a menu entry. An `fn` for the reason
    /// `ext::rail::RailModeSpec::icon` is one.
    pub icon: fn() -> Icon,
    pub place: DbAdminPlace,
    /// What a press on the row, or a pick of the entry, does.
    pub open: fn(&mut AppState, DbAdminTarget, &mut Window, &mut Context<AppState>),
}

impl Slotted for DbAdminSpec {
    fn id(&self) -> SlotId {
        self.id
    }
}

/// Registers an entry in the group its place names. The one way in.
pub fn register(reg: &mut Registry<DbAdminSpec>, spec: DbAdminSpec) {
    let group = match spec.place {
        DbAdminPlace::Group => ids::DB_ADMIN_GROUP,
        DbAdminPlace::Menu(_) => ids::DB_ADMIN_MENU,
    };
    reg.insert(group, spec);
}

/// The base's own entries: the four Admin rows.
pub fn base_registry() -> Registry<DbAdminSpec> {
    let mut reg = Registry::new();
    let row = |id, label, icon: fn() -> Icon, open| DbAdminSpec {
        id,
        label,
        icon,
        place: DbAdminPlace::Group,
        open,
    };
    register(
        &mut reg,
        row(
            ids::DB_ADMIN_ACTIVITY,
            "Activity",
            || crate::ui::kit::KubiqIcon::ModeControl.into(),
            |app, target, _, cx| app.open_db_activity(target.conn, cx),
        ),
    );
    register(
        &mut reg,
        row(
            ids::DB_ADMIN_ROLES,
            "Roles",
            || Icon::new(IconName::User),
            |app, target, _, cx| app.open_db_roles(target.conn, cx),
        ),
    );
    register(
        &mut reg,
        row(
            ids::DB_ADMIN_TABLESPACES,
            "Tablespaces",
            || Icon::new(IconName::User),
            |app, target, _, cx| app.open_db_tablespaces(target.conn, cx),
        ),
    );
    register(
        &mut reg,
        row(
            ids::DB_ADMIN_SETTINGS,
            "Settings",
            || Icon::new(IconName::User),
            |app, target, _, cx| app.open_db_settings_panel(target.conn, cx),
        ),
    );
    reg
}

static RESOLVED: OnceLock<Vec<&'static DbAdminSpec>> = OnceLock::new();

/// Installs the composed registry, before the first window.
///
/// # Panics
/// If the order has already been resolved.
pub fn install(reg: Registry<DbAdminSpec>) {
    if RESOLVED.set(resolve(reg)).is_err() {
        panic!("ext::db_admin: the database admin container was already resolved before install");
    }
}

fn resolve(reg: Registry<DbAdminSpec>) -> Vec<&'static DbAdminSpec> {
    let reg: &'static mut Registry<DbAdminSpec> = Box::leak(Box::new(reg));
    Registry::resolve(reg, GROUPS)
}

fn all() -> &'static [&'static DbAdminSpec] {
    RESOLVED.get_or_init(|| resolve(base_registry()))
}

/// The Admin group's rows, in draw order.
pub fn group_entries() -> impl Iterator<Item = &'static DbAdminSpec> {
    all()
        .iter()
        .copied()
        .filter(|spec| matches!(spec.place, DbAdminPlace::Group))
}

static MENU: OnceLock<Vec<&'static DbAdminSpec>> = OnceLock::new();

/// The menu entries, in draw order, resolved once. A `DbAction::Ext` names one by its index here.
pub fn menu_entries() -> &'static [&'static DbAdminSpec] {
    MENU.get_or_init(|| {
        all()
            .iter()
            .copied()
            .filter(|spec| matches!(spec.place, DbAdminPlace::Menu(_)))
            .collect()
    })
}

/// The entry registered under `id`.
pub fn entry(id: SlotId) -> Option<&'static DbAdminSpec> {
    all().iter().copied().find(|spec| spec.id == id)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The base's own Admin rows are this container's seeded entries, in their old order.
    #[test]
    fn the_base_admin_rows_are_the_seeded_group() {
        let mut reg = base_registry();
        let labels: Vec<_> = reg.resolve(GROUPS).iter().map(|spec| spec.label).collect();
        assert_eq!(labels, ["Activity", "Roles", "Tablespaces", "Settings"]);
        assert!(menu_entries().is_empty());
    }

    /// The removal assertion an edition's boot builds on (`Registry::contains`): each seeded id
    /// is registered, so a removal of it resolves. A removal drops that row alone, and the others
    /// keep their order.
    #[test]
    fn each_seeded_row_can_be_removed() {
        let seeded = [
            ids::DB_ADMIN_ACTIVITY,
            ids::DB_ADMIN_ROLES,
            ids::DB_ADMIN_TABLESPACES,
            ids::DB_ADMIN_SETTINGS,
        ];
        let reg = base_registry();
        for id in seeded {
            assert!(reg.contains(id), "{id} is not seeded");
        }
        let mut reg = base_registry();
        reg.remove(ids::DB_ADMIN_TABLESPACES);
        let labels: Vec<_> = reg.resolve(GROUPS).iter().map(|spec| spec.label).collect();
        assert_eq!(labels, ["Activity", "Roles", "Settings"]);
    }
}
