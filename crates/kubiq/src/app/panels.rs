use super::*;

impl AppState {
    /// The window's arrangement, for the one module that draws it.
    pub fn dock(&self) -> &Entity<DockArea> {
        &self.dock
    }

    /// Which of the three edge regions are on screen, for the titlebar's switches. The dock is
    /// asked rather than a flag beside it, so a region the user emptied reads as closed here too.
    pub fn regions_open(&self, cx: &App) -> (bool, bool, bool) {
        let dock = self.dock.read(cx);
        (
            dock.is_dock_open(dock::placement_of(Region::Left)),
            dock.is_dock_open(dock::placement_of(Region::Bottom)),
            dock.is_dock_open(dock::placement_of(Region::Right)),
        )
    }

    /// Whether the arrangement already holds a panel of one kind, wherever it sits and whether or
    /// not the region it sits in is on screen. A kind this window has never built a panel for is
    /// not in the tree by definition.
    pub(super) fn holds_kind(&self, kind: &PanelKind, cx: &App) -> bool {
        self.panels
            .get(kind)
            .cloned()
            .is_some_and(|panel| dock::holds(&self.dock.clone(), &panel, cx))
    }

    /// The name the user has typed over a tab's own, if any. `WorkbenchPanel::tab` reads this to
    /// override the label it would otherwise compute.
    pub fn tab_name(&self, kind: &PanelKind) -> Option<SharedString> {
        self.tab_names.get(kind).cloned()
    }

    /// Whether the window has built a panel of this kind: one in the dock or queued for it.
    pub fn holds_panel(&self, kind: &PanelKind) -> bool {
        self.panels.contains_key(kind)
    }

    /// Whether a tab is pinned — protected from close. A file's lives on the file itself, since
    /// it is the one pin that is written down; a terminal or a chat tab's is `pinned_tabs`.
    pub fn tab_pinned(&self, kind: &PanelKind, cx: &App) -> bool {
        match kind {
            PanelKind::Item(item) if !item.is_doc() => {
                self.item_file(item, cx).is_some_and(|file| file.pinned)
            }
            PanelKind::Item(item) => self.kb_doc(&item.tab, cx).is_some_and(|doc| doc.pinned),
            _ => self.pinned_tabs.contains(kind),
        }
    }

    /// Whether a tab's right-click menu offers Restart: a terminal whose pane was started by a
    /// configured tool, whose command has since ended.
    ///
    /// A pane whose command is still running has nothing to restart — Close is the row that ends
    /// it — and a shell or a harness pane has no tool to run again. Only a tool with "wait on
    /// exit" is ever both stopped and still on screen, which is exactly the case this answers to.
    pub fn tab_restartable(&self, kind: &PanelKind, _cx: &App) -> bool {
        match kind {
            PanelKind::Terminal(pane_id) => self
                .pane(*pane_id)
                .is_some_and(|pane| pane.tool.is_some() && !pane.running),
            _ => false,
        }
    }

    /// Put an item tab on one of its facets, a press on its subtab row (`ui::item`). The node's
    /// default facet is not written down: the map holds only a choice away from it.
    pub fn set_item_facet(
        &mut self,
        item: crate::state::item::ItemKey,
        facet: crate::state::item::FacetId,
        cx: &mut Context<Self>,
    ) {
        let node = item.describe(self.project(cx));
        match crate::ext::facet::for_node(&node).first() {
            Some(first) if first.id == facet => {
                self.item_facets.remove(&item);
            }
            _ => {
                self.item_facets.insert(item, facet);
            }
        }
        cx.notify();
    }

    /// Flip whether a tab is pinned, the rename menu's Pin/Unpin row.
    pub fn toggle_tab_pin(&mut self, kind: PanelKind, cx: &mut Context<Self>) {
        match &kind {
            PanelKind::Item(item) if !item.is_doc() => {
                let Some(project) = self.item_root(item, cx) else {
                    return;
                };
                let Some(open) = self.projects.get_mut(&project) else {
                    return;
                };
                let Some(file) = open.editor.find_key_mut(&item.tab) else {
                    return;
                };
                file.pinned = !file.pinned;
                self.remember(project, cx);
            }
            PanelKind::Item(item) => {
                let Some(project) = self.project(cx) else {
                    return;
                };
                let Some(open) = self.projects.get_mut(&project) else {
                    return;
                };
                let Some(doc) = open.kb.doc_mut(&item.tab) else {
                    return;
                };
                doc.pinned = !doc.pinned;
            }
            _ => {
                if !self.pinned_tabs.remove(&kind) {
                    self.pinned_tabs.insert(kind);
                }
            }
        }
        cx.notify();
    }

    /// Whether a tab group is the chat home's — the right region, in every mode
    /// ([`PanelKind::chat_home`]).
    ///
    /// The new-chat control has to stay on the strip of that region even where it currently holds
    /// none — Tasks' right region is the task, not a chat, until one is started or attached from
    /// here — so the `+` follows [`Self::is_pane_region`]'s own reasoning: the skin is handed a
    /// node and knows nothing about placement, so the window, which holds the dock, answers.
    pub fn is_chat_region(&self, node: gpui_component::dock::NodeId, cx: &App) -> bool {
        self.dock
            .read(cx)
            .layout(dock::placement_of(Region::Right))
            .is_some_and(|tree| tree.node_ids().contains(&node))
    }

    /// Whether a tab group is one of the pane region's.
    ///
    /// The new-pane control has to stay on the strip of a region the user has emptied, and the
    /// skin that draws it is handed a node and knows nothing about placement — so the window,
    /// which holds the dock, answers.
    pub fn is_pane_region(&self, node: gpui_component::dock::NodeId, cx: &App) -> bool {
        self.dock
            .read(cx)
            .layout(dock::placement_of(Region::Bottom))
            .is_some_and(|tree| tree.node_ids().contains(&node))
    }

    /// Put a region away, or bring it back. The dock remembers the size either way, which is what
    /// makes a toggle non-destructive.
    ///
    /// **Opening a region with nothing in it fills it**, and this is the one place that happens:
    /// a click on the region's switch is the user asking to see something there, where a mode or
    /// project switch is not (`D156`). The bottom exists to hold panes and opens onto a fresh one.
    /// The right in IDE opens onto a chat tab; in Git onto the changes panel; in Tasks onto the
    /// task. The left opens onto that mode's explorer — the IDE's, Git's refs, the knowledge
    /// base's, the agents list — and a mode with no left-hand furniture is left be.
    pub fn toggle_region(&mut self, region: Region, window: &mut Window, cx: &mut Context<Self>) {
        // The user decides about this region now, so a return to a place does not.
        if let Some((root, mode)) = self.place(cx) {
            self.hidden_regions
                .remove(&(root, mode.layout_slot(), region));
        }
        self.dock.update(cx, |dock, cx| {
            dock.toggle_dock(dock::placement_of(region), window, cx);
        });
        let placement = dock::placement_of(region);
        let now_open = self.dock.read(cx).is_dock_open(placement);
        let now_empty = {
            let dock = self.dock.read(cx);
            now_open && dock.is_empty(placement, cx)
        };
        if now_empty {
            let mode = self.workbench.rail_mode;
            // What a side region opened onto nothing fills with is the mode's own furniture where
            // it has some — and a fresh chat tab where the side is the one the conversation calls
            // home. A side that is neither is the user having dragged its panel away on purpose,
            // and the switch leaves it be.
            let furniture = mode_side_furniture(mode, region);
            // Whether that furniture is already in the tree, somewhere the user dragged it to.
            // Read before the match, because there is nothing to put here in that case and the
            // toggle has to be taken back rather than answered.
            let elsewhere = furniture
                .clone()
                .is_some_and(|kind| self.holds_kind(&kind, cx));
            match region {
                Region::Bottom => self.spawn_pane(None, Vec::new(), AgentPicks::default(), cx),
                Region::Centre => {}
                // The mode's furniture is on the other edge: `settle_panels` skips a kind the tree
                // already holds, so asking for it would leave an empty bar the dock writes down as
                // the user's own choice. There is nothing this side can show, so the switch does
                // nothing. A mode with no furniture for the side promised nothing and keeps the
                // edge the user asked for — see [`mode_side_furniture`].
                _ if elsewhere => {
                    self.dock.update(cx, |dock, cx| {
                        dock.toggle_dock(placement, window, cx);
                    });
                }
                _ => match furniture {
                    Some(kind) => self.pending_panels.push(PanelEdit::Open(kind)),
                    // The one place the window has to decide *which* chat tab an empty region
                    // opens onto: a fresh one, attached to nothing.
                    None if region == PanelKind::chat_home(mode) => {
                        if let Some(id) = self.open_chat_tab(cx) {
                            self.pending_panels
                                .push(PanelEdit::Open(PanelKind::Chat(id)));
                        }
                    }
                    None => {}
                },
            }
        }
        cx.notify();
    }

    /// The titlebar's "New terminal" shortcut: bring the bottom region on screen if the user had
    /// put it away, then start a fresh pane in it.
    ///
    /// `toggle_region` already starts a pane on its own when opening the bottom onto nothing — the
    /// case where the region was closed with no panels left in it — so that case is left to it
    /// rather than spawning a second pane on top. Every other case — already open, or reopened onto
    /// panes still in it — has no pane of `toggle_region`'s own coming, so this spawns the one the
    /// shortcut promised.
    pub fn new_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let placement = dock::placement_of(Region::Bottom);
        let (was_open, was_empty) = {
            let dock = self.dock.read(cx);
            (dock.is_dock_open(placement), dock.is_empty(placement, cx))
        };
        if !was_open {
            self.toggle_region(Region::Bottom, window, cx);
        }
        if was_open || !was_empty {
            self.spawn_pane(None, Vec::new(), AgentPicks::default(), cx);
        }
    }

    /// Make sure a pane about to be started has somewhere on screen to land: the IDE if the mode
    /// the window is in has no pane region at all, and the bottom region opened if it is shut.
    ///
    /// **Not `toggle_region`.** That fills an empty bottom with a fresh shell, which is exactly
    /// the wrong thing here — the pane the caller is starting is what fills it, and a shell
    /// beside it is a pane nobody asked for. So the dock is opened directly. A region opened
    /// empty is not closed again by `hide_emptied_regions`: that only fires on a region that
    /// went from holding something to holding nothing.
    /// It is **asked for rather than done here**, because everything that could shut the region
    /// again runs later in the same frame: a mode switch forces the incoming mode's own regions
    /// in `settle_mode`, and a pane closed on the way out empties the region, which
    /// `hide_emptied_regions` closes. So the ask is queued and [`Self::settle_pane_region`]
    /// answers it at the end of the frame, when nothing is left to overrule it.
    pub fn reveal_pane_region(&mut self, cx: &mut Context<Self>) {
        if !self.workbench.rail_mode.has_pane_region() {
            // The window moving itself, not the user moving it: the furniture sweep stays out of
            // it, or starting a pane from Control would take the console with it (`D156`).
            self.enter_rail_mode(RailMode::IDE, false, cx);
        }
        self.pending_pane_region = true;
        cx.notify();
    }

    /// Answer a queued [`Self::reveal_pane_region`]: open the bottom region if it is still shut.
    pub(super) fn settle_pane_region(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !std::mem::take(&mut self.pending_pane_region) {
            return;
        }
        let placement = dock::placement_of(Region::Bottom);
        if self.dock.read(cx).is_dock_open(placement) {
            return;
        }
        self.dock.update(cx, |dock, cx| {
            dock.toggle_dock(placement, window, cx);
        });
        cx.notify();
    }

    /// Close a region the user just emptied — by closing its last panel or dragging it elsewhere —
    /// rather than leaving a bar with nothing in it on screen.
    ///
    /// Runs after every dock layout change, so it has to tell that apart from a region a caller
    /// just opened empty on purpose: [`Self::region_had_content`] is the edge, ticked here, that
    /// only fires once a region goes from holding something to holding nothing.
    pub(super) fn hide_emptied_regions(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut close = Vec::new();
        {
            let dock = self.dock.read(cx);
            let (had_left, had_bottom, had_right) = self.region_had_content;
            let mut check = |region: Region, had: bool| {
                let placement = dock::placement_of(region);
                let open = dock.is_dock_open(placement);
                let empty = dock.is_empty(placement, cx);
                if open && empty && had {
                    close.push(region);
                }
                open && !empty
            };
            self.region_had_content = (
                check(Region::Left, had_left),
                check(Region::Bottom, had_bottom),
                check(Region::Right, had_right),
            );
        }
        if close.is_empty() {
            return;
        }
        // Emptied for the eye only: the panels are there and this place hides them. The place that
        // shows them opens the region again (`Self::return_to_place`).
        if let Some((root, mode)) = self.place(cx) {
            let held = dock::groups(&self.dock, cx);
            for region in &close {
                if held
                    .iter()
                    .any(|(at, _, ids)| at == region && !ids.is_empty())
                {
                    self.hidden_regions
                        .insert((root, mode.layout_slot(), *region));
                }
            }
        }
        self.dock.update(cx, |dock, cx| {
            for region in close {
                dock.toggle_dock(dock::placement_of(region), window, cx);
            }
        });
    }

    /// Collapse a region a whole arrangement was just installed over, if it landed empty.
    ///
    /// [`Self::hide_emptied_regions`] only fires on the edge — a region that *went* from holding
    /// something to holding nothing — because a caller may open one empty on purpose and fill it a
    /// frame later. A restore is not that: the arrangement it installed is final, so an open region
    /// with nothing in it is one the project on screen has no use for. Arming the edge is the whole
    /// of it: the next pass reads the region as having just been emptied and puts it away.
    ///
    /// **A region a queued panel is about to land in is not empty, only a step early.**
    /// `settle_panels` drains that queue later in the same frame, so the edge is left unarmed for
    /// those regions — otherwise entering Git, whose refs and changes are queued by
    /// [`Self::queue_git_furniture`] rather than named by a blob, opens its two side regions and
    /// then puts them away before their panels arrive.
    pub(super) fn collapse_empty_regions(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let incoming = self.incoming_regions();
        self.region_had_content = (
            !incoming.contains(&Region::Left),
            !incoming.contains(&Region::Bottom),
            !incoming.contains(&Region::Right),
        );
        self.hide_emptied_regions(window, cx);
    }

    /// The regions the queued panel edits are about to put something in.
    fn incoming_regions(&self) -> Vec<Region> {
        self.pending_panels
            .iter()
            .filter_map(|edit| match edit {
                PanelEdit::Open(kind) | PanelEdit::Reveal(kind) => {
                    Some(kind.home_in(self.workbench.rail_mode))
                }
                PanelEdit::Close(_) => None,
            })
            .collect()
    }

    /// Queue the Git screen's own panels into their home regions.
    ///
    /// A mode never arranged keeps the tree the last mode had, so the refs and the changes have
    /// to be asked for or the opened left and right regions would show nothing of this screen.
    /// `settle_panels` skips a kind the tree already holds.
    pub(crate) fn queue_git_furniture(&mut self) {
        for kind in [
            PanelKind::GitRefs,
            PanelKind::GitChanges,
            PanelKind::GitHistory,
        ] {
            self.pending_panels.push(PanelEdit::Open(kind));
        }
        // The commit list is the centre of the Git screen.
        self.pending_panels
            .push(PanelEdit::Reveal(PanelKind::GitHistory));
    }

    /// Queue the KB screen's own panel into its home region — the left-edge explorer, on
    /// [`Self::queue_git_furniture`]'s reasoning: a mode never arranged keeps the tree the last
    /// mode had, and the explorer is not named by a blob until one exists.
    pub(crate) fn queue_kb_furniture(&mut self) {
        self.pending_panels
            .push(PanelEdit::Open(PanelKind::Explorer));
    }

    /// Queue the DB screen's own panel into its home region — the left-edge explorer, for
    /// [`Self::queue_kb_furniture`]'s reason. The table and SQL tabs are not furniture: they are
    /// opened from the explorer.
    pub(crate) fn queue_db_furniture(&mut self) {
        self.pending_panels
            .push(PanelEdit::Open(PanelKind::Explorer));
    }

    /// The same for the three other screens with a side panel of their own: the IDE's file
    /// explorer on the left, the board's task on the right, and the agents list on the left. One
    /// kind each, for [`Self::queue_kb_furniture`]'s reason — a first visit to the mode has no
    /// blob naming it.
    ///
    /// **The IDE's explorer is the one that is not optional.** It is never closable and it is how
    /// the files are reached, so a visit to the IDE that no blob arranges asks for it rather than
    /// leaving the left region empty. Asking is all it is: `settle_panels` skips a kind the tree
    /// already holds, so an explorer the user has dragged to another region stays where it was put.
    pub(super) fn queue_mode_furniture(&mut self, mode: RailMode) {
        // The mode's own (`D184`). This used to be a `_ => return` arm, and a contributed mode
        // fell into it: no furniture, no error, an edge opened onto nothing.
        if let Some(furniture) = mode.spec().and_then(|spec| spec.furniture) {
            furniture(self);
        }
    }

    /// Arrive in a lens whose arrangement is already on screen, or was just restored.
    ///
    /// The lens's own explorer is put in its home region when the window holds none — the shared
    /// tree may have been arranged in another lens. The tabs the lens displayed come back at the
    /// end of the frame ([`Self::return_to_place`]).
    pub(super) fn arrive_in_lens(&mut self, mode: RailMode) {
        let explorer = mode
            .spec()
            .and_then(|spec| spec.side_furniture)
            .and_then(|furniture| furniture(Region::Left));
        if let Some(kind) = explorer
            && !self.panels.contains_key(&kind)
        {
            self.pending_panels.push(PanelEdit::Open(kind));
        }
    }

    /// The lens a tab opens in when it is opened from outside the lens on screen (§8.2): the
    /// enabled lens whose `home_for` names the tab's node kind, else the first enabled lens that
    /// admits it, else All.
    pub fn home_lens(&self, kind: &PanelKind, cx: &App) -> RailMode {
        use crate::state::node::NodeKind;
        let node = match kind {
            PanelKind::Item(item) if item.is_doc() => Some(NodeKind::Document),
            PanelKind::Item(item) if item.is_query_file() => Some(NodeKind::QueryFile),
            PanelKind::Item(_) => Some(NodeKind::File),
            other if other.db_key().is_some() => Some(NodeKind::Table),
            _ => None,
        };
        let lenses: Vec<(RailMode, &crate::ext::rail::LensSpec)> = crate::ext::rail::modes()
            .iter()
            .filter_map(|spec| Some((RailMode(spec.id), spec.lens.as_ref()?)))
            .filter(|(mode, _)| self.mode_enabled(*mode, cx))
            .collect();
        node.and_then(|node| {
            lenses
                .iter()
                .find(|(_, lens)| lens.home_for.contains(&node))
        })
        .or_else(|| lenses.iter().find(|(_, lens)| (lens.admits)(kind)))
        .map(|(mode, _)| *mode)
        .unwrap_or(RailMode::EXPLORER)
    }

    /// The lens a project file or folder opens in (§8.2). The first lens that shows the node wins:
    /// the lens `named` (a link's `?lens=`), the current lens, the node kind's home lens, then All.
    /// From a full mode the current lens is skipped. Link arrival and Reveal in Explorer both ask
    /// this.
    pub fn lens_for_file(
        &self,
        path: &str,
        is_dir: bool,
        named: Option<&str>,
        cx: &App,
    ) -> RailMode {
        use crate::state::node::NodeKind;
        let kb_folders = ui::explorer::kb_folders(self, cx);
        let tab = PanelKind::item(path);
        let shows = |mode: RailMode| {
            self.mode_enabled(mode, cx)
                && mode
                    .spec()
                    .and_then(|spec| spec.lens.as_ref())
                    .is_some_and(|lens| lens_shows_file(lens, &tab, path, is_dir, &kb_folders))
        };
        // A query file is a file too: when its home lens does not show it, the file's home may.
        let kinds: &[NodeKind] = match &tab {
            _ if is_dir => &[NodeKind::Folder],
            PanelKind::Item(item) if item.is_query_file() => &[NodeKind::QueryFile, NodeKind::File],
            _ => &[NodeKind::File],
        };
        let named = named.and_then(|slug| {
            crate::ext::rail::modes()
                .iter()
                .find(|spec| spec.slug == slug && spec.lens.is_some())
                .map(|spec| RailMode(spec.id))
        });
        let current = Some(self.workbench.rail_mode).filter(|mode| mode.is_lens());
        let home = kinds.iter().find_map(|kind| {
            crate::ext::rail::modes()
                .iter()
                .filter(|spec| {
                    spec.lens
                        .as_ref()
                        .is_some_and(|l| l.home_for.contains(kind))
                })
                .map(|spec| RailMode(spec.id))
                .find(|mode| shows(*mode))
        });
        named
            .filter(|mode| shows(*mode))
            .or(current.filter(|mode| shows(*mode)))
            .or(home)
            .unwrap_or(RailMode::EXPLORER)
    }

    /// Make sure the lens on screen shows a node of `root` whose tab is `kind` (§8.2): the current
    /// lens stays when it draws `root` and admits the tab, and the tab's home lens comes up
    /// otherwise.
    pub fn land_for(
        &mut self,
        root: crate::state::node::RootKind,
        kind: &PanelKind,
        cx: &mut Context<Self>,
    ) {
        let shows = self
            .workbench
            .rail_mode
            .spec()
            .and_then(|spec| spec.lens.as_ref())
            .is_some_and(|lens| lens.roots.contains(&root) && (lens.admits)(kind));
        if shows {
            return;
        }
        let mode = self.home_lens(kind, cx);
        if mode != self.workbench.rail_mode {
            self.set_rail_mode(mode, cx);
        }
    }

    /// Reveal the node a breadcrumb crumb names in the explorer, through the path Reveal in
    /// Explorer takes for its source.
    ///
    /// `workspace` is the root the item tab reads from (`ItemKey::workspace`). A file crumb of a
    /// tab of another workspace reveals the path in that workspace.
    pub fn reveal_crumb(
        &mut self,
        target: crate::state::item::CrumbTarget,
        workspace: Option<ProjectId>,
        cx: &mut Context<Self>,
    ) {
        use crate::state::item::CrumbTarget;
        match target {
            CrumbTarget::File(path) => {
                if let Some(root) = workspace.or_else(|| self.project(cx)) {
                    let view = crate::state::nav::View::Explorer { path };
                    let mut dest =
                        crate::state::nav::Destination::new(self.project_of(root, cx), view);
                    dest.workspace = workspace.map(|root| root.to_string());
                    self.navigate(dest, cx);
                }
            }
            CrumbTarget::Kb(key) => self.reveal_kb_key(key, cx),
            CrumbTarget::Query(path) => self.reveal_query_file(&path, cx),
        }
    }

    /// Open a tab in its home lens and bring it to the front — what a pick in the hidden-unsaved
    /// list does.
    pub fn open_in_home_lens(&mut self, kind: PanelKind, cx: &mut Context<Self>) {
        let mode = self.home_lens(&kind, cx);
        if mode != self.workbench.rail_mode {
            self.set_rail_mode(mode, cx);
        }
        self.pending_panels.push(PanelEdit::Reveal(kind));
        cx.notify();
    }

    /// Open the list a strip's hidden-unsaved mark asks for.
    pub fn open_hidden_tabs(
        &mut self,
        kinds: Vec<PanelKind>,
        at: (f32, f32),
        cx: &mut Context<Self>,
    ) {
        if self.workbench.open_menu.is_some() {
            self.close_menu(cx);
        }
        self.workbench.hidden_tabs = Some((kinds, at));
        cx.notify();
    }

    /// Open the tab at this row of the hidden-unsaved list, and put the list away.
    pub fn pick_hidden_tab(&mut self, index: usize, cx: &mut Context<Self>) {
        let picked = self
            .workbench
            .hidden_tabs
            .take()
            .and_then(|(kinds, _)| kinds.into_iter().nth(index));
        if let Some(kind) = picked {
            self.open_in_home_lens(kind, cx);
        }
        cx.notify();
    }

    /// Put the hidden-unsaved list away.
    pub fn dismiss_hidden_tabs(&mut self, cx: &mut Context<Self>) {
        self.workbench.hidden_tabs = None;
        cx.notify();
    }

    /// Move the tabs of the arrangements the KB and DB modes saved before the lenses shared one
    /// into the shared one, and forget those arrangements.
    ///
    /// Runs once per project: the entries it reads are removed. Only the tabs move — the explorers
    /// come back as lens furniture ([`Self::arrive_in_lens`]).
    pub(super) fn adopt_legacy_lens_tabs(&mut self, project: ProjectId) {
        let Some(open) = self.projects.get_mut(&project) else {
            return;
        };
        let legacy: Vec<RailMode> = open
            .prefs
            .modes
            .keys()
            .copied()
            .filter(|mode| mode.layout_slot() != *mode)
            .collect();
        if legacy.is_empty() {
            return;
        }
        let mut kinds = Vec::new();
        let mut pages = Vec::new();
        for mode in legacy {
            if let Some(blob) = open
                .prefs
                .modes
                .remove(&mode)
                .and_then(|saved| saved.layout)
            {
                kinds.extend(dock::kinds_in(&blob));
                pages.extend(dock::admin_pages_in(&blob));
            }
        }
        // An admin page saved under its old name opens its admin tab on that page, as it does in
        // `settle_layout`. The first page a tab gets is the one it keeps.
        for (key, page) in pages {
            self.db_admin_pages.entry(key).or_insert(page);
        }
        for kind in kinds {
            let tab = kind.home() == Region::Centre
                && kind != PanelKind::Centre
                // A saved layout never opens an extension panel.
                && kind.ext_key().is_none();
            if tab && !self.panels.contains_key(&kind) {
                self.pending_panels.push(PanelEdit::Open(kind));
            }
        }
        self.store_prefs(project);
    }

    /// Queue one panel into its home region — what a mode's `furniture` is written in terms of.
    pub(crate) fn queue_furniture(&mut self, kind: PanelKind) {
        self.pending_panels.push(PanelEdit::Open(kind));
    }

    /// The panel for one kind, built the first time it is asked for.
    pub(super) fn panel(&mut self, kind: PanelKind, cx: &mut App) -> Entity<WorkbenchPanel> {
        if let Some(panel) = self.panels.get(&kind) {
            return panel.clone();
        }
        let panel = WorkbenchPanel::new(kind.clone(), self.this.clone(), cx);
        self.panels.insert(kind, panel.clone());
        panel
    }

    /// Make the dock's file panels the files of one project.
    ///
    /// **The open files are a project's, and the panels are the window's**, so the two have to be
    /// squared whenever the window changes which project it is pointed at. A saved arrangement
    /// usually carries the incoming project's own file panels and these edits are then no-ops;
    /// a project that has never been written down has none, and this is what gives it them.
    pub(super) fn sync_file_panels(&mut self, project: ProjectId) {
        let wanted: Vec<String> = self
            .projects
            .get(&project)
            .map(|open| {
                // A backing buffer serves another root's tab and is not a tab of this root.
                open.editor
                    .open
                    .iter()
                    .filter(|file| !file.backing)
                    .map(|file| file.key())
                    .collect()
            })
            .unwrap_or_default();

        for kind in self.panels.keys() {
            if let Some(key) = kind.tab_key()
                && !wanted.iter().any(|open| open == key)
            {
                self.pending_panels.push(PanelEdit::Close(kind.clone()));
            }
        }
        for key in wanted {
            let kind = PanelKind::item(key);
            if !self.panels.contains_key(&kind) {
                self.pending_panels.push(PanelEdit::Open(kind));
            }
        }

        // The knowledge base's documents are the same bargain one mode along: the documents are
        // a project's and the panels are the window's, so a switch has to square them or the
        // documents of the project just left would keep their tabs.
        let docs: Vec<String> = self
            .projects
            .get(&project)
            .map(|open| open.kb.docs.iter().map(|doc| doc.key()).collect())
            .unwrap_or_default();
        for kind in self.panels.keys() {
            if let Some(key) = kind.kb_key()
                && !docs.iter().any(|open| open == key)
            {
                self.pending_panels.push(PanelEdit::Close(kind.clone()));
            }
        }
        for key in docs {
            let kind = PanelKind::item(key);
            if !self.panels.contains_key(&kind) {
                self.pending_panels.push(PanelEdit::Open(kind));
            }
        }

        // The database tabs, the same bargain: a project coming back asks for its open tabs. The
        // other direction is not squared here — a saved leaf naming a tab this process no longer
        // holds is hidden, not removed (`PanelKind::is_drawn`), and the table package decides
        // whether a restored table re-queries.
        let db_keys: Vec<(String, bool)> = self
            .projects
            .get(&project)
            .map(|open| {
                open.db
                    .tables
                    .iter()
                    .map(|tab| (tab.key.clone(), true))
                    .chain(open.db.sqls.iter().map(|tab| (tab.key(), false)))
                    .collect()
            })
            .unwrap_or_default();
        for (key, is_table) in db_keys {
            let kind = match is_table {
                true => PanelKind::DbItem(key),
                false => PanelKind::DbSql(key),
            };
            if !self.panels.contains_key(&kind) {
                self.pending_panels.push(PanelEdit::Open(kind));
            }
        }
        let admins: Vec<String> = self
            .projects
            .get(&project)
            .map(|open| open.db.admins.iter().map(|tab| tab.key.clone()).collect())
            .unwrap_or_default();
        for key in admins {
            let kind = PanelKind::DbAdmin(key);
            if !self.panels.contains_key(&kind) {
                self.pending_panels.push(PanelEdit::Open(kind));
            }
        }
        let plans: Vec<String> = self
            .projects
            .get(&project)
            .map(|open| open.db.plans.iter().map(|tab| tab.key.clone()).collect())
            .unwrap_or_default();
        for key in plans {
            let kind = PanelKind::DbPlan(key);
            if !self.panels.contains_key(&kind) {
                self.pending_panels.push(PanelEdit::Open(kind));
            }
        }
        let objects: Vec<String> = self
            .projects
            .get(&project)
            .map(|open| open.db.objects.iter().map(|tab| tab.key.clone()).collect())
            .unwrap_or_default();
        for key in objects {
            let kind = PanelKind::DbItem(key);
            if !self.panels.contains_key(&kind) {
                self.pending_panels.push(PanelEdit::Open(kind));
            }
        }
        let docs: Vec<String> = self
            .projects
            .get(&project)
            .map(|open| open.db.docs.iter().map(|tab| tab.key.clone()).collect())
            .unwrap_or_default();
        for key in docs {
            let kind = PanelKind::DbDocs(key);
            if !self.panels.contains_key(&kind) {
                self.pending_panels.push(PanelEdit::Open(kind));
            }
        }
        let listings: Vec<String> = self
            .projects
            .get(&project)
            .map(|open| {
                open.store
                    .listings
                    .iter()
                    .map(|tab| tab.key.clone())
                    .collect()
            })
            .unwrap_or_default();
        for key in listings {
            let kind = PanelKind::StoreListing(key);
            if !self.panels.contains_key(&kind) {
                self.pending_panels.push(PanelEdit::Open(kind));
            }
        }
        let preview = self
            .projects
            .get(&project)
            .and_then(|open| open.store.preview.as_ref().map(|p| p.key.clone()));
        if let Some(key) = preview {
            let kind = PanelKind::StorePreview(key);
            if !self.panels.contains_key(&kind) {
                self.pending_panels.push(PanelEdit::Open(kind));
            }
        }
        let requests: Vec<String> = self
            .projects
            .get(&project)
            .map(|open| open.api.tabs.iter().map(|tab| tab.key.clone()).collect())
            .unwrap_or_default();
        for key in requests {
            let kind = PanelKind::ApiRequest(key);
            if !self.panels.contains_key(&kind) {
                self.pending_panels.push(PanelEdit::Open(kind));
            }
        }
    }

    /// Make the dock's named-board tabs the enabled boards of one project (`T-360`), the same
    /// bargain [`Self::sync_file_panels`] strikes for files. The default board is the centre panel
    /// and has no tab of its own here.
    pub(super) fn sync_board_panels(&mut self, project: ProjectId) {
        let wanted: Vec<String> = self
            .projects
            .get(&project)
            .map(|open| {
                open.board
                    .boards
                    .tabs()
                    .iter()
                    .filter(|b| !b.id.is_default())
                    .map(|b| b.id.as_str().to_string())
                    .collect()
            })
            .unwrap_or_default();
        for kind in self.panels.keys() {
            if let Some(key) = kind.board_key()
                && !wanted.iter().any(|id| id == key)
            {
                self.pending_panels.push(PanelEdit::Close(kind.clone()));
            }
        }
        // Board tabs are Tasks' furniture: queued only there, or the open lands in whatever mode
        // is on screen and the mode-owned sweep drops it. Entering Tasks settles the layout,
        // which runs this again.
        if self.workbench.rail_mode != RailMode::TASKS {
            return;
        }
        for key in wanted {
            // Queued whether or not the panel entity exists: a mode switch drops the placement and
            // keeps the entity, and `Open` is a no-op for a panel the dock already holds.
            self.pending_panels
                .push(PanelEdit::Open(PanelKind::Board(key)));
        }
    }

    /// Make the dock's project provider tabs the ones that the project has. Like the boards', they
    /// are queued only in Tasks mode.
    pub(super) fn sync_work_panels(&mut self, cx: &App) {
        // Until the providers of this project are known, a restored tab keeps its place.
        if !self.providers.loaded || self.providers.project != self.project(cx) {
            return;
        }
        let wanted = self.work_keys(cx);
        for kind in self.panels.keys() {
            if let Some(key) = kind.work_key()
                && !wanted.iter().any(|one| one == key)
            {
                self.pending_panels.push(PanelEdit::Close(kind.clone()));
            }
        }
        if self.workbench.rail_mode == RailMode::TASKS {
            for key in wanted {
                self.pending_panels
                    .push(PanelEdit::Open(PanelKind::Work(key)));
            }
        }
    }

    /// Make the dock's chat panels the tabs of one project, the same way [`Self::sync_file_panels`]
    /// squares the file panels.
    ///
    /// **This is a chat tab's real population**, not `dock::restore` or `dock::default_layout` —
    /// both of those only ever draw scaffolding or reattach an id this window already held, since
    /// a chat id is minted fresh every process and never the host's to confirm. Called whenever a
    /// project is entered — including the first time, right after [`OpenProject::new`] has seeded
    /// its one default tab — and again at the end of [`Self::settle_layout`], so a restore that
    /// dropped an unknown id or fell back to scaffolding is squared with the truth immediately
    /// rather than left a frame behind.
    pub(super) fn sync_chat_panels(&mut self, project: ProjectId) {
        let wanted: Vec<ChatId> = self
            .projects
            .get(&project)
            .map(|open| open.chats.iter().map(|tab| tab.id).collect())
            .unwrap_or_default();

        for kind in self.panels.keys() {
            if let Some(id) = kind.chat_id()
                && !wanted.contains(&id)
            {
                self.pending_panels.push(PanelEdit::Close(kind.clone()));
            }
        }
        for id in wanted {
            let kind = PanelKind::Chat(id);
            if !self.panels.contains_key(&kind) {
                self.pending_panels.push(PanelEdit::Open(kind));
            }
        }
    }

    /// Put the panels that arrived on a message into the dock, and take out the ones that left.
    ///
    /// Drained in `render`, which is the same device the pending focus and the arrived files use,
    /// and for the same reason: both halves of a panel's life need a window.
    ///
    /// **Nothing is added here on the strength of a state flag.** This used to put the search panel
    /// back whenever `search.active` was set, which made an unfinished search — one the window
    /// switched project or mode away from — re-add the panel on the next frame IDE was on screen,
    /// over whatever arrangement the user had left. A search's *only* way into the dock is
    /// [`Self::reveal_search`], which the titlebar's icon, the ⌘F binding and
    /// [`Self::search_for`] all go through and which adds the panel if the tree does not hold it —
    /// so the guarantee the flag was standing in for is already the gesture's, and the panel's
    /// presence is the arrangement's business alone.
    ///
    /// Answers with the panels the queue revealed, for [`Self::return_to_place`].
    pub(super) fn settle_panels(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<PanelKind> {
        let mut revealed = Vec::new();
        // The outline follows the tab on screen, and a tab switch does not pass through here on a
        // message — it is noticed in the frame that draws the new one.
        self.settle_outline(cx);
        self.settle_foreign_items(cx);
        self.settle_compares(cx);
        let queue = std::mem::take(&mut self.pending_panels);
        let asked: Vec<PanelKind> = queue
            .iter()
            .filter_map(|edit| match edit {
                PanelEdit::Reveal(kind) => Some(kind.clone()),
                PanelEdit::Open(_) | PanelEdit::Close(_) => None,
            })
            .collect();
        for edit in queue {
            match edit {
                PanelEdit::Open(kind) => {
                    // A browser tab of a project in the background, which an agent can open. The
                    // project holds the tab, and `Self::enter_project` queues it again.
                    if !self.belongs_here(&kind, cx) {
                        continue;
                    }
                    // An unattached chat tab is only worth a panel in a region that is asking to
                    // be filled: a project is seeded with one empty tab (`seeded_chats`), and
                    // adding it here is what used to leave an empty agent panel in the right
                    // region and open the region onto it. A tab with an agent behind it is not
                    // idle and passes — which is how a persistent agent's claim gets its panel
                    // without a `Reveal` and without the region moving
                    // (`AppState::settle_persistent_chat`). Only `Open` is filtered at all: a
                    // `Reveal` is the user asking for a chat by name.
                    if self.is_idle_chat(&kind, cx) {
                        continue;
                    }
                    let home = kind.home_in(self.workbench.rail_mode);
                    let panel = self.panel(kind, cx);
                    // A saved arrangement is rebuilt before this queue is drained, so a file panel
                    // can already be in the tree by the time the edit that asked for it is read.
                    // Adding it twice would be two tabs on one file.
                    if dock::holds(&self.dock.clone(), &panel, cx) {
                        continue;
                    }
                    // A browser tab nobody asked to see joins its group behind the tab on display,
                    // and the saved layout does not take the addition as the user's. A tab of the
                    // project providers does the same, and so does the tab of a space.
                    let kind = panel.read(cx).kind();
                    let behind = (kind.browser_key().is_some()
                        || kind.work_key().is_some()
                        || kind.ext_key().is_some())
                        && !asked.contains(panel.read(cx).kind());
                    if behind {
                        let written = self.is_settled_echo(cx);
                        let mut shown = dock::displayed(&self.dock, cx);
                        // With no file open, the page behind a space hides, so the space is in front.
                        if self.space_alone(panel.read(cx).kind(), cx) {
                            shown.clear();
                        }
                        dock::add(&self.dock.clone(), &panel, home, window, cx);
                        dock::reselect(&self.dock.clone(), &shown, window, cx);
                        if written {
                            self.note_settled(cx);
                        }
                        continue;
                    }
                    dock::add(&self.dock.clone(), &panel, home, window, cx);
                }
                PanelEdit::Reveal(kind) => {
                    // Asked for in a place the window has left since: it is not put in this one.
                    if !self.belongs_here(&kind, cx) {
                        continue;
                    }
                    let home = kind.home_in(self.workbench.rail_mode);
                    revealed.push(kind.clone());
                    let panel = self.panel(kind, cx);
                    dock::reveal(&self.dock.clone(), &panel, home, window, cx);
                }
                PanelEdit::Close(kind) => {
                    if let Some(panel) = self.panels.remove(&kind) {
                        dock::remove(&self.dock.clone(), &panel, window, cx);
                    }
                }
            }
        }
        // A panel that a saved arrangement brought back gets its agent here.
        if self.holds_kind(&PanelKind::KubiqAgent, cx) {
            self.open_kubiq_agent(cx);
        }
        revealed
    }

    /// Whether this is the tab of a space that comes to the centre of a lens with no file open.
    fn space_alone(&self, kind: &PanelKind, cx: &App) -> bool {
        let area = crate::ui::spaces::docks::is_centre_area;
        kind.ext_key().is_some_and(area)
            && matches!(self.workbench.rail_mode, RailMode::IDE | RailMode::EXPLORER)
            && self
                .open_project(cx)
                .is_some_and(|open| open.editor.open.is_empty())
    }

    /// Whether a panel kind is a chat tab attached to nothing, bound for a right region that is
    /// not asking for one — anything but open and empty.
    ///
    /// A tab with no conversation behind it is the empty agent panel, and the only region worth
    /// putting one in is one the user has just opened onto nothing: that is
    /// [`Self::toggle_region`]'s gesture, and the tab is the answer to it. **A region already
    /// holding something is not asking** (`D156`): [`Self::sync_chat_panels`] queues an `Open` for
    /// every tab the project has whenever a project or a mode settles, and letting the seeded tab
    /// through wherever the right region happened to be open is what put a chat beside Git's
    /// changes panel that nobody opened there and then wrote it into Git's blob.
    ///
    /// A tab with an agent behind it is not idle and is worth a panel wherever it lands, and a
    /// `Reveal` — every gesture that makes or picks a chat — does not come through here at all.
    fn is_idle_chat(&self, kind: &PanelKind, cx: &App) -> bool {
        let Some(id) = kind.chat_id() else {
            return false;
        };
        let attached = self
            .open_project(cx)
            .and_then(|open| open.chats.iter().find(|tab| tab.id == id))
            .is_some_and(|tab| tab.attached.is_some());
        if attached {
            return false;
        }
        let placement = dock::placement_of(PanelKind::chat_home(self.workbench.rail_mode));
        let dock = self.dock.read(cx);
        !(dock.is_dock_open(placement) && dock.is_empty(placement, cx))
    }

    /// Put a rail mode's regions where that mode wants them, on the frame after the switch.
    ///
    /// A mode with a saved arrangement is restored whole by [`Self::settle_layout`] and never
    /// reaches here. A mode with none got its defaults forced instead: the region a mode's default
    /// says is off screen is put away, a region it says is on screen is brought back. Idempotent —
    /// a region already where the mode wants it is not toggled.
    pub(super) fn settle_mode(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((left, bottom, right)) = self.pending_regions.take() else {
            return;
        };
        let dock = self.dock.clone();
        // The tree is still the one of the mode before. The panel of the Kubiq agent is closed in a
        // mode until the user opens it there (`D345`).
        if let Some(panel) = self.panels.remove(&PanelKind::KubiqAgent) {
            dock::remove(&dock, &panel, window, cx);
        }
        dock.update(cx, |dock, cx| {
            for (region, want_open) in [
                (Region::Left, left),
                (Region::Bottom, bottom),
                (Region::Right, right),
            ] {
                let placement = dock::placement_of(region);
                if want_open != dock.is_dock_open(placement) {
                    dock.toggle_dock(placement, window, cx);
                }
            }
        });
    }

    /// Take the window's own furniture out of the tree, on a switch of project or of mode.
    ///
    /// **Search and the log are asked for, never inherited** (`D156`): both are opened by a
    /// gesture, for one project on one screen, and a panel that followed the switch would be a
    /// panel the next thing the dock says writes down as the target's own. Help is the one that
    /// travels, and only in follow mode — the panel whose whole contract is to keep up with where
    /// the reader is standing. A mode that had any of the three open when it was left named them
    /// in its own blob, and the restore below puts them back; that is the only way they come.
    ///
    /// **Follow mode's help is the one panel a switch puts back on screen**, and it is the one
    /// exception (`D156`). Leaving it in the tree is not enough: the arrangement landing over it
    /// may have the region it sits in shut, and a leftover is added rather than revealed — so help
    /// would be in the tree, off screen, and written into the incoming mode's blob that way. A
    /// panel whose whole contract is to keep up with the reader is a user gesture deferred, so it
    /// is revealed. Queued rather than done here, because [`Self::settle_panels`] drains the queue
    /// after the restore and after the regions it settled on have been forced back.
    fn sweep_furniture(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut sweep = vec![PanelKind::Search, PanelKind::References, PanelKind::Logs];
        if self.help.follow {
            // Only a panel that was on screen travels. Help the reader never opened, or closed,
            // is not brought up by a mode switch.
            if self.holds_kind(&PanelKind::Help, cx) {
                self.pending_panels.push(PanelEdit::Reveal(PanelKind::Help));
            }
        } else {
            sweep.push(PanelKind::Help);
        }
        for kind in sweep {
            if let Some(panel) = self.panels.remove(&kind) {
                dock::remove(&self.dock.clone(), &panel, window, cx);
            }
        }
    }

    /// Take out of the tree every panel that does not belong to the place on screen
    /// ([`Self::belongs_here`]). Answers whether there was one.
    ///
    /// A mode with no saved arrangement keeps the tree of the mode before it, so a restore is not
    /// the only way such a panel stays. The entity is kept, and the removal is not a close
    /// (`WorkbenchPanel::displace`): the layout of the panel's own place brings it back.
    fn sweep_strangers(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let strangers: Vec<Entity<WorkbenchPanel>> = self
            .panels
            .iter()
            .filter(|(kind, panel)| panel.read(cx).attached() && !self.belongs_here(kind, cx))
            .map(|(_, panel)| panel.clone())
            .collect();
        for panel in &strangers {
            panel.update(cx, |panel, _| panel.displace());
            dock::remove(&self.dock.clone(), panel, window, cx);
        }
        !strangers.is_empty()
    }

    /// Rebuild a saved arrangement, on the frame after it arrives.
    ///
    /// A layout this build cannot use — a stale version, or one whose panels it has all lost — is
    /// discarded for the arrangement a fresh window opens in, rather than half-applied.
    pub(super) fn settle_layout(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // The window furniture goes before anything is installed over it — see `reset_furniture`.
        let reset = std::mem::take(&mut self.reset_furniture);
        if reset {
            self.sweep_furniture(window, cx);
        }
        let swept = self.sweep_strangers(window, cx);
        let Some(saved) = self.pending_layout.take() else {
            // A project with nothing written down keeps the tree it arrived on, so the region the
            // furniture just left has to be put away rather than left as an empty bar.
            if reset || swept {
                self.collapse_empty_regions(window, cx);
                self.note_settled(cx);
            }
            return;
        };
        let dock = self.dock.clone();
        let panels = std::mem::take(&mut self.panels);
        // Which of them are on screen *now*, read before the restore rearranges the tree. A blob
        // written before a panel was revealed cannot name it, and dropping it is the panel
        // vanishing a frame after the user asked for it.
        let on_screen: Vec<PanelKind> = panels
            .iter()
            .filter(|(_, panel)| dock::holds(&dock, panel, cx))
            .map(|(kind, _)| kind.clone())
            .collect();
        // The order of the tabs now. The map has none, and the leftovers below go back in this one.
        let strip = self
            .layout_blob(cx)
            .map(|now| dock::kinds_in(&now))
            .unwrap_or_default();
        let app = self.this.clone();
        // The chats of the project on screen. Entering another project closed their panels, and
        // an id the project still holds is one this process made.
        let chats: HashSet<ChatId> = self
            .open_project(cx)
            .map(|open| open.chats.iter().map(|tab| tab.id).collect())
            .unwrap_or_default();
        // The extension panels and browser tabs the saved arrangement may put back: those opened
        // here in this process.
        let strangers: HashSet<PanelKind> = dock::kinds_in(&saved)
            .into_iter()
            .chain(panels.keys().cloned())
            .filter(|kind| !self.belongs_here(kind, cx))
            .collect();
        let mut kept = HashMap::new();
        {
            let mut build = |kind: PanelKind, cx: &mut App| {
                // **A terminal or a chat panel is never built here unless it is already known.**
                // A saved leaf names a pane or a chat id, and neither is this window's to trust on
                // its say-so alone: a pane exists because the coordinator says so, and a chat id
                // is minted fresh every process — so one this window did not already hold, this
                // run or the last, is dropped rather than rebuilt from a stale name. A chat tab's
                // *real* population is `Self::sync_chat_panels`, driven by `OpenProject::chats`,
                // not this restore.
                //
                // A chat tab of the project on screen is the exception: the id is this process's
                // own, and the leaf says where the tab was and whether it was in front.
                if (kind.pane().is_some() || kind.chat_id().is_some())
                    && !panels.contains_key(&kind)
                    && !kept.contains_key(&kind)
                    && !kind.chat_id().is_some_and(|id| chats.contains(&id))
                {
                    return None;
                }
                // An extension panel opens by a gesture only, and comes back only where it was
                // opened. A layout on disk can name one that was never opened there.
                if strangers.contains(&kind) {
                    return None;
                }
                Some(
                    kept.entry(kind.clone())
                        .or_insert_with(|| {
                            panels
                                .get(&kind)
                                .cloned()
                                .unwrap_or_else(|| WorkbenchPanel::new(kind, app.clone(), cx))
                        })
                        .clone(),
                )
            };
            // A layout from before the admin tab names each page's own panel. The tab it restores
            // into opens on that page.
            for (key, page) in dock::admin_pages_in(&saved) {
                self.db_admin_pages.insert(key, page);
            }
            if !dock::restore(&dock, &saved, &mut build, window, cx) {
                dock::default_layout(&dock, &mut build, window, cx, self.workbench.rail_mode);
            }
        }
        // A panel the window holds that the restored arrangement does not name is put back in its
        // home region rather than dropped: a pane spawned in another mode, a file opened while a
        // different arrangement was on screen, or anything at all when the blob was discarded and
        // the default arrangement was installed over it. Losing one would leave a live pane or an
        // open tab with nothing drawing it.
        //
        // A panel that was on screen when this ran keeps its place for the same reason one frame
        // later: the blob predates it. A panel the user closed is not on screen and does not come
        // back — closing is what took it out of the tree.
        //
        // **A leftover is added, never revealed** (`D156`). A reveal opens the region it lands in,
        // and the arrangement just installed is the one the user left this mode or this project
        // in: a switch that opened an edge for a panel the blob does not name would be the window
        // rearranging itself, and the dock's own `LayoutChanged` would then write that
        // rearrangement down as the user's. Which regions are on screen is read here and forced
        // back below, because adding to a region no blob named makes one, and a made one is open.
        let open_before = self.regions_open(cx);
        // The tab each group displays now is the one the saved arrangement named. A leftover
        // joins a group as its displayed tab, so the selection is put back after the adds.
        let shown = dock::displayed(&dock, cx);
        let mut leftovers: Vec<_> = panels.into_iter().collect();
        leftovers.sort_by_key(|(kind, _)| {
            let at = strip.iter().position(|one| one == kind);
            at.unwrap_or(usize::MAX)
        });
        for (kind, panel) in leftovers {
            if kept.contains_key(&kind) {
                continue;
            }
            // **A chat tab is placed by the user, never by a switch** (`D156`) — the same rule
            // search and the log answer to, one kind along. A chat is drawn in every mode about a
            // project, so a tab open in the IDE is a leftover everywhere; adding it would put a
            // conversation beside Git's changes that nobody opened there, and the dock's own
            // `LayoutChanged` would write it into Git's blob as the user's own.
            //
            // The **panel is kept and only the placement dropped**: the entity is the one thing a
            // rebuild cannot make again — a chat id is minted fresh every process, so a tree this
            // window no longer holds the panel for is a tab the mode's own blob can never bring
            // back — and `Self::sync_chat_panels` reads the same map and would queue an `Open`
            // for a kind missing from it, putting the tab back in by the other door.
            //
            // **A mission panel is the same rule** (`T-256`). Both its shapes are `Free` and both
            // are opened by a gesture — the side panel on the right, the full view in the centre —
            // so one left open in Agents mode was a leftover in every other mode, added to the
            // incoming mode's right or centre group by the branch below. `dock::add` joins a group
            // as its displayed tab, so the mission covered whatever the user had left there — the
            // chat tab, the agents columns — and the dock's own `LayoutChanged` then wrote it into
            // that mode's blob as if the user had asked for it. The mode that *was* arranged to
            // hold it names it in its own blob and the restore above brings it back there, which
            // is the only way it comes.
            //
            // The panel is kept for the chat's second reason one step weaker: a mission panel is
            // rebuildable from its payload, but keeping the entity keeps what it had scrolled to.
            //
            // **Dropping the placement is not the user closing the tab** (`T-52`). The library
            // reports a panel the arrangement was installed over exactly as it reports one whose
            // × was clicked, and `WorkbenchPanel::on_removed` tells the two apart by the panel
            // being put back in the same edit — which is the one thing this branch deliberately
            // does not do. So the sweep said so itself: `closed_chat_tab` took the tab out of
            // `OpenProject::chats` and the panel out of this map, and the mode's own blob was
            // then naming a leaf nothing could rebuild — the right region came back empty, was
            // collapsed, and the emptied arrangement was written over the blob. The panel is told
            // the window is the one taking it out, and only when it was on screen, so the flag is
            // consumed by the removal it was set for.
            if kind.chat_id().is_some() || kind.mission_id().is_some() {
                if on_screen.contains(&kind) {
                    panel.update(cx, |panel, _| panel.displace());
                }
                kept.insert(kind, panel);
                continue;
            }
            // An extension panel opened elsewhere and a browser tab of another project: the
            // entity is kept, and `Self::sweep_strangers` already took it out of the tree.
            if strangers.contains(&kind) {
                kept.insert(kind, panel);
                continue;
            }
            // A mode's own panels belong to that mode's blob. Putting one back here would leave a
            // panel this mode hides in this mode's tree.
            // A tab from another workspace has no tab key, but it is a file tab all the same.
            let restorable = !kind.is_mode_owned()
                && (kind.pane().is_some()
                    || kind.tab_key().is_some()
                    || kind.item_key().is_some_and(|item| item.is_foreign())
                    || kind.ext_key().is_some()
                    || kind.browser_key().is_some()
                    || on_screen.contains(&kind));
            if restorable {
                let home = kind.home_in(self.workbench.rail_mode);
                dock::add(&dock, &panel, home, window, cx);
                kept.insert(kind, panel);
            }
        }
        self.panels = kept;
        dock::reselect(&dock, &shown, window, cx);
        // The regions the restore settled on, put back where an add made one.
        let (left, bottom, right) = open_before;
        self.dock.update(cx, |dock, cx| {
            for (region, open) in [
                (Region::Left, left),
                (Region::Bottom, bottom),
                (Region::Right, right),
            ] {
                let placement = dock::placement_of(region);
                if !open && dock.is_dock_open(placement) {
                    dock.toggle_dock(placement, window, cx);
                }
            }
        });
        // **Nothing here puts a view mode back on a file** (T-202). The mode lives on the
        // `OpenFile`, in memory, and the `OpenFile` outlives every rebuild this function does — a
        // rail-mode switch and a project switch both keep it — so `Self::settle_visibility` is
        // already the only thing that moves a mode, and it moves it from the file to the panel,
        // never the other way. A restart is the one case where the file is fresh, and a fresh
        // file opens in the default: `AppState::markdown_open`.
        if let Some(project) = self.project(cx) {
            // A chat leaf this rebuild dropped for naming an id the window did not already hold
            // (or a fallback default's own throwaway scaffold, when the restore failed outright)
            // is cleaned up the same way `Self::enter_project` gets the first one in: by squaring
            // the tree with `OpenProject::chats`, which is the tab's actual source of truth.
            self.sync_chat_panels(project);
            self.sync_board_panels(project);
            self.sync_work_panels(cx);
        }
        self.collapse_empty_regions(window, cx);
        self.note_settled(cx);
        cx.notify();
    }

    /// Remember the arrangement this settle ended on, so the `LayoutChanged` it is about to fire
    /// is not written back over the mode's blob as the user's own choice (`D156`).
    ///
    /// **A settle rearranges the window without being asked to**: it installs a blob, puts
    /// leftovers back, and collapses a region that landed empty. The dock says so the way it says
    /// anything, and the subscription that hears it writes the arrangement down — so a mode whose
    /// blob names a region the settle then found empty has that region rewritten as shut, which is
    /// the write-back this card exists to stop. The blob is left saying what the user left it
    /// saying instead, and is repaired the next time they arrange anything.
    ///
    /// Comparing the arrangement is the whole of the mechanism, and it has to be: the dock's event
    /// is delivered after this frame's update has finished, so a flag set across the settle is
    /// already cleared by the time anything could read it. An arrangement still exactly the one
    /// the settle installed is the settle's own echo; anything else is a real edit.
    pub(super) fn note_settled(&mut self, cx: &App) {
        self.settled_layout = Some(self.current_layout(cx));
    }

    /// Whether the arrangement on screen is the one written down for `place`.
    pub(super) fn is_written_down(&self, (root, mode): place::Place, cx: &App) -> bool {
        self.projects
            .get(&root)
            .and_then(|open| open.prefs.modes.get(&mode.layout_slot()))
            .is_some_and(|saved| *saved == self.current_layout(cx))
    }

    /// The arrangement on screen, shaped as [`AppState::remember`] would write it down.
    pub(super) fn current_layout(&self, cx: &App) -> prefs::ModeLayout {
        let (show_left, show_bottom, show_right) = self.regions_open(cx);
        prefs::ModeLayout {
            show_left,
            show_bottom,
            show_right,
            layout: self.layout_blob(cx),
        }
    }

    /// Whether the arrangement is still exactly the one the last settle installed — see
    /// [`Self::note_settled`].
    pub(super) fn is_settled_echo(&self, cx: &App) -> bool {
        self.settled_layout
            .as_ref()
            .is_some_and(|settled| *settled == self.current_layout(cx))
    }

    /// Tell every panel whether it is drawn.
    ///
    /// **The window pushes this rather than the panel reading it back.** The dock asks a panel
    /// whether it is visible while it is reconciling a tree — which happens from inside this
    /// window's own update, when a region is toggled, a panel is added, or the arrangement is
    /// written down — and a panel reading `AppState` there would be reading an entity that is
    /// already leased. So the answer is kept current here, where the facts are, and the panel only
    /// repeats it.
    pub(super) fn settle_visibility(&mut self, cx: &mut Context<Self>) {
        let is_ide = self.workbench.is_ide();
        let has_project = self.project(cx).is_some();
        let rail_mode = if is_ide {
            None
        } else {
            Some(self.workbench.rail_mode)
        };
        let on_screen: Vec<PaneId> = self
            .open_project(cx)
            .map(|open| open.panes.iter().map(|pane| pane.id).collect())
            .unwrap_or_default();
        // The tab keys the project on screen holds, and the layout each of them is in. Read
        // once: every file panel asks the same two questions of it. The knowledge base's open
        // documents are in the same map — they are the same `OpenFile`, their keys are in a key
        // space of their own, and `is_drawn` is where the two are told apart.
        let mut files: HashMap<String, ViewLayout> = self
            .editor(cx)
            .map(|editor| {
                editor
                    .open
                    .iter()
                    .map(|file| (file.key(), file.layout))
                    .collect()
            })
            .unwrap_or_default();
        let docs: Vec<(String, ViewLayout)> = self
            .open_project(cx)
            .map(|open| {
                open.kb
                    .docs
                    .iter()
                    .map(|doc| (doc.key(), doc.layout))
                    .collect()
            })
            .unwrap_or_default();
        files.extend(docs);
        // The database tabs are in a key space of their own and have no view layout; `file_open`
        // answers for them from the project's `DbState`.
        let db = self.open_project(cx).map(|open| &open.db);
        let lens = rail_mode
            .or(Some(RailMode::IDE))
            .and_then(|mode| mode.spec())
            .and_then(|spec| spec.lens.as_ref());

        let work = self.work_keys(cx);
        let mut each = Vec::with_capacity(self.panels.len());
        for kind in self.panels.keys() {
            let key = kind.tab_key().or_else(|| kind.kb_key());
            let db_tab = kind.db_key();
            let browser_open = kind.browser_key().is_some_and(|key| {
                self.open_project(cx)
                    .is_some_and(|open| open.browser.tab(key).is_some())
            });
            let board_enabled = kind.board_key().is_some_and(|id| {
                self.open_project(cx).is_some_and(|open| {
                    open.board.boards.tabs().iter().any(|b| b.id.as_str() == id)
                })
            });
            let at = Visibility {
                is_ide,
                has_project,
                rail_mode,
                pane_on_screen: kind.pane().is_some_and(|id| on_screen.contains(&id)),
                file_open: match db_tab {
                    Some(key) => db.is_some_and(|db| db.holds_tab(key)),
                    // An extension panel is "open" in the project and mode it was opened in.
                    None if kind.ext_key().is_some() => kind
                        .ext_key()
                        .is_some_and(|key| self.ext_open_here(key, cx)),
                    None if kind.board_key().is_some() => board_enabled,
                    None if kind.work_key().is_some() => kind
                        .work_key()
                        .is_some_and(|key| work.iter().any(|one| one == key)),
                    None if kind.store_key().is_some() => kind.store_key().is_some_and(|key| {
                        self.open_project(cx)
                            .is_some_and(|open| open.store.holds_tab(key))
                    }),
                    None if kind.api_key().is_some() => kind.api_key().is_some_and(|key| {
                        self.open_project(cx)
                            .is_some_and(|open| open.api.tab(key).is_some())
                    }),
                    None if kind.browser_key().is_some() => browser_open,
                    // A query store file is open while its SQL tab is.
                    None if kind.item_key().is_some_and(|item| item.is_store_query()) => kind
                        .item_key()
                        .and_then(|item| item.query_address())
                        .is_some_and(|address| {
                            db.is_some_and(|db| db.query_tab(&address).is_some())
                        }),
                    None => key.is_some_and(|key| files.contains_key(key)),
                },
                any_file_open: false,
            };
            each.push((kind.clone(), at, key.map(str::to_string)));
        }
        // In a lens the centre steps aside for the open tabs the lens admits, and for the tab of a
        // space that stands in the centre. Outside one, any open file is enough.
        let any_file_open = match lens {
            Some(lens) => each.iter().any(|(kind, at, _)| {
                at.file_open && kind.is_lens_governed() && (lens.admits)(kind)
            }),
            None => !files.is_empty(),
        };
        let space_open = each.iter().any(|(kind, at, _)| {
            let area = crate::ui::spaces::docks::is_centre_area;
            at.file_open && kind.ext_key().is_some_and(area)
        });

        let mut changed = false;
        for (kind, mut at, key) in each {
            let Some(panel) = self.panels.get(&kind) else {
                continue;
            };
            at.any_file_open = any_file_open || (space_open && kind == PanelKind::Centre);
            let drawn = kind.is_drawn(at);
            let key = key.as_deref();
            let layout = key
                .and_then(|key| files.get(key).copied())
                .unwrap_or_default();
            let terminal_focus = kind
                .pane()
                .and_then(|pane_id| self.terminals.get(&pane_id))
                .map(|terminal| terminal.view.read(cx).focus_handle().clone())
                // A request tab's own handle is below its key context, so its shortcuts work when
                // the panel comes forward.
                .or_else(|| {
                    let tab = self.api(cx)?.tab(kind.api_key()?)?;
                    Some(tab.widgets.as_ref()?.focus.clone())
                });
            changed |= panel.update(cx, |panel, _| {
                panel.set_terminal_focus(terminal_focus);
                let visible = panel.set_visible(drawn);
                panel.set_layout(layout) || visible
            });
        }
        if changed {
            cx.notify();
        }
        self.settle_hidden_marks(cx);
    }

    /// Whether a tab holds changes a close would lose: a file or a document with unsaved edits, a
    /// database tab with a pending batch, or a document tab with an unsaved edit. The hidden-unsaved mark counts these.
    pub(crate) fn tab_dirty(&self, kind: &PanelKind, cx: &App) -> bool {
        let db = self.open_project(cx).map(|open| &open.db);
        match kind {
            PanelKind::Item(item) if item.is_doc() => {
                self.kb_doc(&item.tab, cx).is_some_and(|doc| doc.dirty())
            }
            PanelKind::Item(item) => self.item_file(item, cx).is_some_and(|file| file.dirty()),
            PanelKind::DbItem(key) => db.is_some_and(|db| db.item_close_blocked(key)),
            PanelKind::DbAdmin(key) => db.is_some_and(|db| db.admin_close_blocked(key)),
            PanelKind::DbDocs(key) => db.is_some_and(|db| db.docs_close_blocked(key)),
            _ => false,
        }
    }

    /// Decide which strip's hidden-unsaved mark lists which tabs. A drawn group lists its own
    /// hidden dirty tabs. A group with no tab on screen is not drawn, so its hidden dirty tabs go
    /// on the first drawn group: the centre's first, else the first in any region. With no drawn
    /// group, they go to `hidden_unplaced`, and the status bar shows them.
    fn settle_hidden_marks(&mut self, cx: &App) {
        let by_id: HashMap<PanelId, (&PanelKind, bool)> = self
            .panels
            .iter()
            .map(|(kind, panel)| {
                (
                    PanelId::from(panel.entity_id()),
                    (kind, panel.read(cx).is_visible()),
                )
            })
            .collect();
        let mut marks: HashMap<gpui_component::dock::NodeId, Vec<PanelKind>> = HashMap::new();
        let mut carried = Vec::new();
        let mut carrier = None;
        for (_, node, panels) in dock::groups(&self.dock, cx) {
            let held: Vec<(&PanelKind, bool)> = panels
                .iter()
                .filter_map(|id| by_id.get(id).copied())
                .collect();
            let drawn = held.iter().any(|(_, visible)| *visible);
            let dirty: Vec<PanelKind> = held
                .iter()
                .filter(|(kind, visible)| !visible && self.tab_dirty(kind, cx))
                .map(|(kind, _)| (*kind).clone())
                .collect();
            if !drawn {
                carried.extend(dirty);
                continue;
            }
            carrier.get_or_insert(node);
            if !dirty.is_empty() {
                marks.insert(node, dirty);
            }
        }
        // With no group drawn at all, the status bar shows the mark.
        if let Some(node) = carrier
            && !carried.is_empty()
        {
            marks
                .entry(node)
                .or_default()
                .extend(std::mem::take(&mut carried));
        }
        self.hidden_unplaced = carried;
        *self.hidden_marks.borrow_mut() = marks;
    }

    /// Put back any panel the user dropped somewhere its kind forbids.
    pub(super) fn enforce_placement(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let kinds: HashMap<PanelId, PanelKind> = self
            .panels
            .iter()
            .map(|(kind, panel)| (PanelId::from(panel.entity_id()), kind.clone()))
            .collect();
        let dock = self.dock.clone();
        dock::enforce_placement(&dock, &|id| kinds.get(&id).cloned(), window, cx);
    }
}

/// The panel a mode calls home in one of its side regions, if it has one there.
///
/// Read by [`AppState::toggle_region`] alone, and only for the region the user has just opened
/// onto nothing: **opening an edge is a gesture and deserves an answer, a switch is not** (`D156`).
/// A region a restore left open and empty is closed rather than filled — see
/// [`AppState::collapse_empty_regions`].
///
/// Teams and Tasks have no left-hand furniture, and Teams' right is the inspector its own screen
/// draws inline rather than a dockable panel, so neither names a kind here.
/// The explorer is IDE furniture that is never closed (`PanelKind::closable`), so an IDE left
/// opened onto nothing is one the user dragged it out of. Where it went is preserved: an explorer
/// still in the tree is left where it was put and the switch is taken back instead —
/// [`AppState::toggle_region`] holds that half of the rule, because a panel that cannot be put
/// here is the caller's problem, not this table's.
fn mode_side_furniture(mode: RailMode, region: Region) -> Option<PanelKind> {
    // The mode's own (`D184`). This used to be a `_ => None` arm over a `(RailMode, Region)`
    // tuple — the second of the two silent defaults a contributed mode fell into.
    mode.spec()
        .and_then(|spec| spec.side_furniture)
        .and_then(|table| table(region))
}

/// Whether a lens shows a project file or folder (§8.2): it draws the project files root, its leaf
/// filter passes the path, and it admits the file's tab. A folder has no tab, so only the first two
/// apply to one.
fn lens_shows_file(
    lens: &crate::ext::rail::LensSpec,
    tab: &PanelKind,
    path: &str,
    is_dir: bool,
    kb_folders: &[String],
) -> bool {
    lens.roots.contains(&crate::state::node::RootKind::Files)
        && (lens.leaves)(path, is_dir, kb_folders)
        && (is_dir || (lens.admits)(tab))
}
