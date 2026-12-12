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

/// A setting's value as the list writes it: the value and its unit, and the size or time it
/// makes when a larger unit reads better (`16384 × 8kB = 128 MB`, `4096 kB = 4 MB`,
/// `60000 ms = 1 min`). A value that is not a positive number (`-1` is often "off") is not scaled.
pub fn value_text(setting: &PgSetting) -> String {
    let Some(unit) = setting.unit.as_deref().filter(|u| !u.is_empty()) else {
        return setting.setting.clone();
    };
    let plain = format!("{} {unit}", setting.setting);
    let Some(human) = setting
        .setting
        .parse::<f64>()
        .ok()
        .filter(|v| *v > 0.0)
        .and_then(|v| scaled(v, unit))
    else {
        return plain;
    };
    let digits = unit.find(|c: char| !c.is_ascii_digit()).unwrap_or(0);
    if digits > 0 {
        format!("{} × {unit} = {human}", setting.setting)
    } else if human == plain {
        plain
    } else {
        format!("{plain} = {human}")
    }
}

/// `value` in `unit` (`8kB`, `kB`, `MB`, `B`, `us`, `ms`, `s`, `min`, `h`, `d`), written in the
/// largest unit it reaches. `None`: a unit the panel does not know.
fn scaled(value: f64, unit: &str) -> Option<String> {
    const SIZES: [(&str, f64); 5] = [
        ("B", 1.0),
        ("kB", 1024.0),
        ("MB", 1048576.0),
        ("GB", 1073741824.0),
        ("TB", 1099511627776.0),
    ];
    const TIMES: [(&str, f64); 6] = [
        ("us", 0.001),
        ("ms", 1.0),
        ("s", 1000.0),
        ("min", 60000.0),
        ("h", 3600000.0),
        ("d", 86400000.0),
    ];
    let at = unit.find(|c: char| !c.is_ascii_digit()).unwrap_or(0);
    let times: f64 = if at == 0 {
        1.0
    } else {
        unit[..at].parse().ok()?
    };
    let base = &unit[at..];
    let scale = SIZES
        .iter()
        .find(|(u, _)| *u == base)
        .map(|_| &SIZES[..])
        .or_else(|| TIMES.iter().find(|(u, _)| *u == base).map(|_| &TIMES[..]))?;
    let factor = scale.iter().find(|(u, _)| *u == base)?.1;
    let total = value * times * factor;
    let (name, size) = scale
        .iter()
        .rev()
        .find(|(_, size)| total >= *size)
        .unwrap_or(&scale[0]);
    let n = total / size;
    let text = if (n - n.round()).abs() < 0.05 {
        format!("{}", n.round())
    } else {
        format!("{n:.1}")
    };
    Some(format!("{text} {name}"))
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

    #[test]
    fn a_value_is_scaled_to_a_human_size_or_time() {
        let text = |value: &str, unit: Option<&str>| {
            let mut s = setting("x", "c");
            s.setting = value.into();
            s.unit = unit.map(String::from);
            value_text(&s)
        };
        assert_eq!(text("16384", Some("8kB")), "16384 × 8kB = 128 MB");
        assert_eq!(text("4096", Some("kB")), "4096 kB = 4 MB");
        assert_eq!(text("1536", Some("kB")), "1536 kB = 1.5 MB");
        assert_eq!(text("64", Some("MB")), "64 MB");
        assert_eq!(text("512", Some("B")), "512 B");
        assert_eq!(text("60000", Some("ms")), "60000 ms = 1 min");
        assert_eq!(text("200", Some("ms")), "200 ms");
        assert_eq!(text("3600", Some("s")), "3600 s = 1 h");
        assert_eq!(text("1", Some("min")), "1 min");
        // not a positive number, an unknown unit, or no unit: as read
        assert_eq!(text("-1", Some("kB")), "-1 kB");
        assert_eq!(text("0", Some("ms")), "0 ms");
        assert_eq!(text("5", Some("parsecs")), "5 parsecs");
        assert_eq!(text("on", None), "on");
    }
}
