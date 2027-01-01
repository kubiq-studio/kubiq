//! What this window holds of a notebook's interactive charts: one [`Chart`] for each tab that is
//! open. What moves them is `app/notebook_outputs.rs`, and the tab is `ui/notebook/chart.rs`.

use std::collections::HashMap;
use std::sync::Arc;

use kubiq_notebook::chart::Figure;

use crate::ext::ids::CHART_PANEL;
use crate::state::notebook::Key;
use crate::web_export::bridge::CanvasPalette;

/// Every chart tab of this window, by the key of its panel.
#[derive(Default)]
pub struct Charts {
    pub tabs: HashMap<String, Chart>,
    /// Whether the loop that reads the frames runs.
    pub polling: bool,
}

pub struct Chart {
    pub figure: Arc<Figure>,
    /// The `text/plain` of the output, for a window that cannot show the page.
    pub plain: Option<String>,
    pub session: Option<Session>,
    /// Why there is no page. *Try again* clears it.
    pub failed: Option<String>,
}

impl Chart {
    pub fn new(figure: Arc<Figure>, plain: Option<String>) -> Self {
        Self {
            figure,
            plain,
            session: None,
            failed: None,
        }
    }

    /// Take what the cell printed now. Returns whether the chart changed.
    pub fn refresh(&mut self, figure: &Arc<Figure>) -> bool {
        if Arc::ptr_eq(&self.figure, figure) || self.figure.json == figure.json {
            return false;
        }
        self.figure = figure.clone();
        if let Some(session) = &mut self.session {
            session.stale = true;
        }
        true
    }
}

/// The web panel behind a tab.
pub struct Session {
    pub token: String,
    pub url: String,
    /// Whether the chrome said that it is ready.
    pub ready: bool,
    /// Whether the chrome does not have the figure of the tab yet.
    pub stale: bool,
    /// The colours that the chrome has.
    pub palette: Option<CanvasPalette>,
}

/// The address of a session stops working when its tab goes, or its window.
impl Drop for Session {
    fn drop(&mut self) {
        crate::web_export::close_session(&self.token);
    }
}

/// The panel key of the chart in output `i` of `cell`.
pub fn panel_key(key: &Key, cell: &str, i: usize) -> String {
    format!("{}/{}/{cell}/{i}/{}", CHART_PANEL.0, key.0, key.1)
}

/// The sentence over a chart that needs something the page does not load.
pub fn notice(figure: &Figure) -> Option<String> {
    figure.on_a_map().then(|| {
        "This chart uses a map. Map outlines are on the internet, and this page loads nothing \
         from there."
            .to_string()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn figure(kind: &str) -> Arc<Figure> {
        let json = format!(r#"{{"data":[{{"type":"{kind}"}}],"layout":{{}}}}"#);
        Arc::new(kubiq_notebook::chart::from_json(&json).unwrap())
    }

    #[test]
    fn a_new_figure_replaces_the_old_one_and_the_same_one_does_not() {
        let mut chart = Chart::new(figure("bar"), None);
        assert!(!chart.refresh(&figure("bar")));
        assert!(chart.refresh(&figure("pie")));
        assert_eq!(chart.figure.facts(), figure("pie").facts());
    }

    #[test]
    fn only_a_map_has_a_notice() {
        assert!(notice(&figure("choropleth")).is_some());
        assert!(notice(&figure("bar")).is_none());
    }
}
