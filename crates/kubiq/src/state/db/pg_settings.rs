//! The Settings panel of an advanced PostgreSQL connection: every server setting the host read
//! (`DbSettings`, `pg_settings`), the filter, and the categories folded shut. **Read-only**:
//! editing the configuration is a Studio stage, not this one.
//!
//! **One panel per connection**, keyed `dbsettings:<conn>`.

use std::any::Any;
use std::collections::HashSet;

use kubiq_db::pg::PgSetting;
use kubiq_proto::ids::{DbConnId, DbQueryId};

use super::table::describe_failure;

/// What every Settings panel key starts with.
const PREFIX: &str = "dbsettings:";

/// The panel key of one connection's Settings panel: `dbsettings:<conn>`.
pub fn db_settings_key(conn: DbConnId) -> String {
    format!("{PREFIX}{conn}")
}

/// The connection a Settings panel key names.
pub fn db_settings_from_key(key: &str) -> Option<DbConnId> {
    key.strip_prefix(PREFIX)?.parse::<DbConnId>().ok()
}

/// One connection's Settings panel.
pub struct DbSettingsTab {
    pub key: String,
    pub conn: DbConnId,
    /// The `DbSettings` whose reply is still wanted.
    pub request: Option<DbQueryId>,
    /// Whether the settings were asked for at all. A restored panel asks once the connections
    /// arrive.
    pub requested: bool,
    /// The settings, or why they could not be read.
    pub settings: Option<Result<Vec<PgSetting>, String>>,
    /// The filter, lowercase-matched against the name, the description and the category.
    pub filter: String,
    /// The categories folded shut.
    pub folded: HashSet<String>,
    /// The widgets this panel owns, built in `render`. Opaque here.
    pub widgets: Option<Box<dyn Any>>,
}

impl DbSettingsTab {
    pub fn new(conn: DbConnId) -> Self {
        Self {
            key: db_settings_key(conn),
            conn,
            request: None,
            requested: false,
            settings: None,
            filter: String::new(),
            folded: HashSet::new(),
            widgets: None,
        }
    }

    pub fn loading(&self) -> bool {
        self.request.is_some()
    }

    /// Take a `DbSettingsResult`. A reply naming any other request is stale.
    pub fn accept(
        &mut self,
        request: DbQueryId,
        result: Result<Vec<PgSetting>, kubiq_proto::db::DbFailure>,
    ) -> bool {
        if self.request != Some(request) {
            return false;
        }
        self.request = None;
        self.settings = Some(result.map_err(|failure| describe_failure(&failure)));
        true
    }

    /// Fold a category shut, or open it again.
    pub fn toggle_fold(&mut self, category: &str) {
        if !self.folded.remove(category) {
            self.folded.insert(category.to_string());
        }
    }

    /// The settings that pass the filter, grouped by category: categories sorted by name, and
    /// the settings of each sorted by name.
    pub fn grouped(&self) -> Vec<(String, Vec<&PgSetting>)> {
        let Some(Ok(settings)) = &self.settings else {
            return Vec::new();
        };
        let needle = self.filter.trim().to_lowercase();
        let mut groups: Vec<(String, Vec<&PgSetting>)> = Vec::new();
        for setting in settings.iter().filter(|s| {
            needle.is_empty()
                || [&s.name, &s.short_desc, &s.category]
                    .iter()
                    .any(|t| t.to_lowercase().contains(&needle))
        }) {
            match groups.iter_mut().find(|(c, _)| *c == setting.category) {
                Some((_, list)) => list.push(setting),
                None => groups.push((setting.category.clone(), vec![setting])),
            }
        }
        groups.sort_by(|a, b| a.0.cmp(&b.0));
        for (_, list) in &mut groups {
            list.sort_by(|a, b| a.name.cmp(&b.name));
        }
        groups
    }

    /// How many settings wait for a restart.
    pub fn pending_restart(&self) -> usize {
        match &self.settings {
            Some(Ok(settings)) => settings.iter().filter(|s| s.pending_restart).count(),
            _ => 0,
        }
    }
}

/// A setting's value as the list writes it: the value and its unit (`4096 kB`).
pub fn value_text(setting: &PgSetting) -> String {
    match &setting.unit {
        Some(unit) if !unit.is_empty() => format!("{} {unit}", setting.setting),
        _ => setting.setting.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setting(name: &str, category: &str) -> PgSetting {
        PgSetting {
            name: name.into(),
            setting: "1".into(),
            category: category.into(),
            short_desc: format!("About {name}."),
            ..PgSetting::default()
        }
    }

    fn tab() -> DbSettingsTab {
        let mut tab = DbSettingsTab::new(DbConnId::generate());
        let request = DbQueryId::generate();
        tab.request = Some(request);
        assert!(tab.accept(
            request,
            Ok(vec![
                setting("work_mem", "Resource Usage / Memory"),
                setting("autovacuum", "Autovacuum"),
                PgSetting {
                    pending_restart: true,
                    ..setting("shared_buffers", "Resource Usage / Memory")
                },
            ])
        ));
        tab
    }

    #[test]
    fn a_key_reads_back_and_a_stale_reply_is_dropped() {
        let conn = DbConnId::generate();
        assert_eq!(db_settings_from_key(&db_settings_key(conn)), Some(conn));
        assert_eq!(db_settings_from_key("dbroles:x"), None);
        let mut tab = tab();
        assert!(!tab.accept(DbQueryId::generate(), Ok(vec![])));
        assert_eq!(tab.pending_restart(), 1);
    }

    #[test]
    fn settings_group_by_category_and_sort_by_name() {
        let tab = tab();
        let groups = tab.grouped();
        let names: Vec<(&str, Vec<&str>)> = groups
            .iter()
            .map(|(c, list)| (c.as_str(), list.iter().map(|s| s.name.as_str()).collect()))
            .collect();
        assert_eq!(
            names,
            vec![
                ("Autovacuum", vec!["autovacuum"]),
                (
                    "Resource Usage / Memory",
                    vec!["shared_buffers", "work_mem"]
                ),
            ]
        );
    }

    #[test]
    fn the_filter_reads_name_description_and_category() {
        let mut tab = tab();
        tab.filter = "WORK".into();
        assert_eq!(tab.grouped().len(), 1);
        tab.filter = "memory".into();
        assert_eq!(tab.grouped()[0].1.len(), 2);
        tab.filter = "nothing".into();
        assert!(tab.grouped().is_empty());
        tab.toggle_fold("Autovacuum");
        assert!(tab.folded.contains("Autovacuum"));
        tab.toggle_fold("Autovacuum");
        assert!(tab.folded.is_empty());
        let mut s = setting("work_mem", "x");
        s.unit = Some("kB".into());
        assert_eq!(value_text(&s), "1 kB");
    }
}
