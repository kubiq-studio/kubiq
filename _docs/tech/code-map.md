---
id: tech-code-map
title: Code map
kind: tech
status: current
summary: Generated map of the application's source tree, and the inverted index from every file to the documents that anchor it.
read_when: you changed a file and need to know which documents owe an update, or you are looking for where something lives
updated: 2026-12-06
verified: 2026-09-23
depends_on: [tech-structure]
review_cycle: monthly
---

# Code map

Two generated blocks: the application's source tree, and the inversion of every document's
`code_anchors` frontmatter. `just docs-index` rewrites both; `just docs-check` fails if they are
stale. The descriptions beside tree entries are written by hand and survive regeneration — add one
by editing the line and running the command again.

The scope is `crates/kubiq/src`. The harness library draws its own tree in
`crates/agent-manager/AGENTS.md`, because it owns its documentation — see
[`agent-manager.md`](./agent-manager.md).

For the rules about what belongs in each of these files, read
[`project-structure.md`](./project-structure.md); this document says only where things are.

## The tree

<!-- generated:begin tree -->

```
crates/kubiq-proto/src/
├── bus.rs
├── ids.rs
├── lib.rs
├── log.rs
├── messages.rs
├── policy.rs
├── projects.rs
├── files.rs
├── work.rs
├── git.rs
├── settings.rs
├── conversation.rs
├── search.rs
├── connectors.rs
├── repos.rs
├── stats.rs
├── wire.rs
├── assist.rs
├── notifications.rs
├── tools.rs
├── mcp.rs
├── quota.rs
├── carrier.rs
├── drone/
│   ├── manifest.rs
│   └── mod.rs
├── kb.rs
├── acp.rs
├── feedback.rs
├── help.rs
├── ask.rs
├── plan.rs
├── blocks.rs
├── mission.rs
├── tasksrc.rs
├── catalog.rs
├── db.rs
├── merge.rs
├── update.rs
├── ssh.rs
├── browser.rs
├── remote_tools.rs
├── tunnel.rs
├── notebook.rs
├── runbook.rs
├── history.rs
├── workspace.rs
├── nav.rs
├── publish.rs
├── share.rs
├── ext.rs
├── discovery.rs
├── exec.rs
├── tests.rs
├── store.rs
├── figure.rs
├── canvas.rs
├── api.rs
├── providers.rs
└── spaces.rs

crates/kubiq-host/src/
├── pty/
│   ├── mod.rs
│   ├── stop/
│   │   └── tests.rs
│   └── stop.rs
├── agent.rs
├── coordinator.rs
├── lib.rs
├── policy.rs
├── store/
│   ├── file.rs
│   ├── memory.rs
│   ├── mod.rs
│   ├── harness.rs
│   ├── usage.rs
│   ├── plan.rs
│   ├── project_dir.rs
│   └── browser_history.rs
├── atomic.rs
├── config.rs
├── gc.rs
├── health.rs
├── projects.rs
├── files/
│   ├── mod.rs
│   ├── path.rs
│   ├── diff.rs
│   ├── browse.rs
│   ├── related.rs
│   └── ignored.rs
├── work/
│   ├── mock.rs
│   └── mod.rs
├── reply.rs
├── git/
│   ├── mod.rs
│   ├── graph.rs
│   ├── history.rs
│   ├── observe.rs
│   ├── nested.rs
│   ├── write.rs
│   ├── worktree.rs
│   ├── release.rs
│   └── auth.rs
├── settings.rs
├── shells.rs
├── conversation.rs
├── search/
│   ├── ceiling.rs
│   ├── fallback.rs
│   ├── mod.rs
│   ├── walk.rs
│   ├── worker.rs
│   └── hits.rs
├── watch/
│   └── mod.rs
├── cli_shortcut.rs
├── shell_integration.rs
├── links.rs
├── connectors/
│   ├── app.rs
│   ├── flow.rs
│   ├── http.rs
│   ├── mod.rs
│   ├── providers.rs
│   ├── store.rs
│   ├── tls.rs
│   ├── refresh.rs
│   ├── az.rs
│   └── own.rs
├── index/
│   ├── admit.rs
│   ├── ceiling.rs
│   ├── mod.rs
│   ├── text.rs
│   └── symbols.rs
├── repos/
│   ├── clone.rs
│   ├── list.rs
│   ├── mod.rs
│   └── lend.rs
├── remote.rs
├── assist/
│   ├── apple.rs
│   ├── mod.rs
│   ├── stub.rs
│   ├── subject.rs
│   ├── api.rs
│   └── providers.rs
├── notifications/
│   ├── mod.rs
│   └── os.rs
├── host_path.rs
├── environment.rs
├── conversation_record.rs
├── host_meta.rs
├── mcp/
│   ├── catalogue.rs
│   ├── mod.rs
│   ├── registry.rs
│   ├── server.rs
│   ├── tools.rs
│   ├── tasks.rs
│   ├── kb.rs
│   ├── help.rs
│   ├── ask.rs
│   ├── plan.rs
│   ├── mission.rs
│   ├── sql/
│   │   ├── blobs.rs
│   │   ├── encode.rs
│   │   ├── mod.rs
│   │   ├── confirm.rs
│   │   ├── copy.rs
│   │   ├── utility.rs
│   │   ├── plan_tools.rs
│   │   ├── plans.rs
│   │   ├── docs.rs
│   │   └── space.rs
│   ├── archify.rs
│   ├── browser.rs
│   ├── remote.rs
│   ├── notebook.rs
│   ├── runbook.rs
│   ├── workspaces.rs
│   ├── auth.rs
│   ├── proxy.rs
│   ├── relay.rs
│   ├── sign_in.rs
│   ├── code_nav.rs
│   ├── ext.rs
│   ├── discovery.rs
│   ├── testing.rs
│   ├── store/
│   │   ├── confirm.rs
│   │   ├── mod.rs
│   │   ├── tests.rs
│   │   └── space.rs
│   ├── figure.rs
│   ├── canvas.rs
│   ├── spaces.rs
│   ├── space_user.rs
│   ├── browser/
│   │   └── space.rs
│   ├── agents.rs
│   ├── cli.rs
│   ├── cross.rs
│   ├── projects.rs
│   ├── format.rs
│   └── space_channel.rs
├── web_assets/
│   ├── manifest.rs
│   ├── mod.rs
│   ├── archive.rs
│   ├── manifest_drawio.rs
│   ├── manifest_canvas.rs
│   └── manifest_plotly.rs
├── quota.rs
├── carrier.rs
├── drone/
│   └── mod.rs
├── kb/
│   ├── mod.rs
│   ├── store.rs
│   ├── sync.rs
│   ├── ops.rs
│   └── vault.rs
├── feedback/
│   ├── api.rs
│   ├── issues.rs
│   ├── mod.rs
│   └── keychain.rs
├── help/
│   ├── archive.rs
│   └── mod.rs
├── ask.rs
├── plan/
│   ├── mod.rs
│   ├── blocks.rs
│   ├── lines.rs
│   ├── provenance.rs
│   ├── service.rs
│   ├── lineage.rs
│   └── queue.rs
├── mission/
│   ├── mod.rs
│   ├── prompts.rs
│   └── runner.rs
├── armed.rs
├── tasksrc/
│   ├── mod.rs
│   ├── store.rs
│   ├── sync.rs
│   ├── trello.rs
│   ├── outbound.rs
│   ├── service.rs
│   ├── github/
│   │   ├── api.rs
│   │   ├── forge.rs
│   │   └── mod.rs
│   ├── projects/
│   │   ├── agents.rs
│   │   ├── asks.rs
│   │   ├── copies.rs
│   │   ├── drafts.rs
│   │   ├── local.rs
│   │   ├── memory.rs
│   │   ├── mod.rs
│   │   ├── pulls.rs
│   │   ├── steps.rs
│   │   ├── verbs.rs
│   │   └── view.rs
│   ├── forge.rs
│   ├── line.rs
│   ├── rights.rs
│   ├── scenario.rs
│   └── wire.rs
├── catalog.rs
├── runners/
│   ├── just.rs
│   ├── make.rs
│   ├── mise.rs
│   ├── npm.rs
│   └── mod.rs
├── db/
│   ├── jobs.rs
│   ├── mod.rs
│   ├── secrets.rs
│   ├── session.rs
│   ├── store.rs
│   ├── tests.rs
│   ├── agent.rs
│   ├── editors.rs
│   ├── tunnel.rs
│   ├── copy.rs
│   ├── maintenance.rs
│   ├── reach.rs
│   ├── utility.rs
│   ├── queries.rs
│   ├── docs.rs
│   └── kept.rs
├── archify.rs
├── updates/
│   ├── apply.rs
│   ├── feed.rs
│   └── mod.rs
├── acp.rs
├── browser.rs
├── drone_modes.rs
├── trust.rs
├── harness_agents.rs
├── notebook/
│   ├── kernel.rs
│   ├── mod.rs
│   ├── zmtp.rs
│   ├── news.rs
│   ├── server.rs
│   ├── server_none.rs
│   └── tests.rs
├── cells.rs
├── env_resolver.rs
├── runbook.rs
├── history.rs
├── nav/
│   ├── files.rs
│   ├── lookup.rs
│   ├── mod.rs
│   └── references.rs
├── share/
│   ├── mod.rs
│   ├── pack.rs
│   └── send.rs
├── publish.rs
├── ext.rs
├── discovery/
│   ├── draft.rs
│   ├── mod.rs
│   └── section.rs
├── exec/
│   ├── env.rs
│   ├── mod.rs
│   ├── store.rs
│   └── user.rs
├── tests/
│   ├── mod.rs
│   ├── run.rs
│   ├── store.rs
│   └── unit.rs
├── data/
│   ├── cred.rs
│   ├── mod.rs
│   ├── registry.rs
│   ├── secrets.rs
│   ├── session.rs
│   ├── store.rs
│   ├── tests.rs
│   └── agent.rs
├── figures/
│   ├── mod.rs
│   ├── placing.rs
│   ├── store.rs
│   └── illustrator.rs
├── canvas/
│   ├── templates/
│   │   ├── chart.html
│   │   ├── flow.html
│   │   ├── layers.html
│   │   └── timeline.html
│   ├── bundle.rs
│   ├── mod.rs
│   ├── page.rs
│   ├── prompt.rs
│   ├── runs.rs
│   ├── save.rs
│   ├── shell.html
│   ├── store.rs
│   └── tests.rs
├── shelf.rs
├── api/
│   ├── tests/
│   │   └── send.rs
│   ├── collection.rs
│   ├── history.rs
│   ├── mod.rs
│   ├── scope.rs
│   ├── secrets.rs
│   ├── send.rs
│   ├── store.rs
│   ├── tests.rs
│   └── values.rs
├── spaces/
│   ├── bench.rs
│   ├── mod.rs
│   ├── agent_runs.rs
│   ├── connections.rs
│   ├── secrets.rs
│   ├── tools.rs
│   ├── instances.rs
│   ├── listen.rs
│   ├── talk.rs
│   └── trace.rs
├── coordinator/
│   ├── crew.rs
│   └── cross.rs
├── crew.rs
└── digest.rs

crates/kubiq/src/
├── state/
│   ├── mod.rs
│   ├── chat.rs
│   ├── editor.rs
│   ├── workbench.rs
│   ├── windows.rs
│   ├── logs.rs
│   ├── prefs.rs
│   ├── when.rs
│   ├── agents.rs
│   ├── layout.rs
│   ├── board.rs
│   ├── work.rs
│   ├── dock.rs
│   ├── scene.rs
│   ├── diagrams.rs
│   ├── sink.rs
│   ├── viewport.rs
│   ├── file_picker.rs
│   ├── git.rs
│   ├── settings.rs
│   ├── conversation.rs
│   ├── search.rs
│   ├── explorer/
│   │   ├── filter.rs  the go-to-file substring filter
│   │   ├── keys.rs    keyboard navigation
│   │   ├── menu.rs    the row context menu
│   │   ├── mod.rs     `ExplorerState`, `FileNode`, `Row`, `GitStatus`
│   │   ├── rows.rs    flattening the tree into drawable rows
│   │   ├── tree.rs    listing, `merge`, expansion
│   │   ├── templates.rs
│   │   └── sections.rs
│   ├── vim/
│   │   ├── mod.rs
│   │   ├── motion.rs
│   │   ├── object.rs
│   │   ├── search.rs
│   │   └── step.rs
│   ├── nav.rs
│   ├── nav/
│   │   └── text.rs
│   ├── navigator.rs
│   ├── clone.rs
│   ├── stats.rs
│   ├── image_edit.rs
│   ├── remote.rs
│   ├── notifications.rs
│   ├── new_agent.rs
│   ├── policy.rs
│   ├── a2ui/
│   │   ├── checkable-inputs.json
│   │   ├── contact-form.json
│   │   ├── icons-and-text.json
│   │   ├── kitchen-sink.json
│   │   ├── tabs-icons-buttons.json
│   │   ├── action.rs
│   │   ├── bindings.json
│   │   ├── eval.rs
│   │   ├── live.rs
│   │   ├── path.rs
│   │   ├── svg.rs
│   │   ├── kubiq-catalog-demo.json
│   │   ├── kubiq-catalog.json
│   │   ├── value.rs
│   │   ├── svg/
│   │   │   └── cost.rs
│   │   ├── chart.rs
│   │   ├── controls.json
│   │   ├── dashboard.json
│   │   ├── data.rs
│   │   ├── explorer.json
│   │   └── transient.rs
│   ├── a2ui.rs
│   ├── remote_hosts.rs
│   ├── web_panel.rs
│   ├── script.rs
│   ├── kb.rs
│   ├── feedback.rs
│   ├── help.rs
│   ├── overlay.rs
│   ├── teams.rs
│   ├── shapes.rs
│   ├── teamsim.rs
│   ├── ui_id.rs
│   ├── ask.rs
│   ├── plan.rs
│   ├── new_mission.rs
│   ├── document.rs
│   ├── status.rs
│   ├── mission.rs
│   ├── wbs.rs
│   ├── zoom.rs
│   ├── tasksrc.rs
│   ├── catalog.rs
│   ├── run_picker.rs
│   ├── db/
│   │   ├── form.rs
│   │   ├── mod.rs
│   │   ├── pending.rs
│   │   ├── sql.rs
│   │   ├── table.rs
│   │   ├── tree.rs
│   │   ├── open_file.rs
│   │   ├── activity.rs
│   │   ├── analyzer.rs
│   │   ├── changes.rs
│   │   ├── copy.rs
│   │   ├── jobs.rs
│   │   ├── maintenance.rs
│   │   ├── object.rs
│   │   ├── pg_settings.rs
│   │   ├── roles.rs
│   │   ├── tablespaces.rs
│   │   ├── utility.rs
│   │   ├── ms_changes.rs
│   │   ├── ms_principals.rs
│   │   ├── admin.rs
│   │   ├── item.rs
│   │   ├── queries.rs
│   │   ├── analyzer/
│   │   │   ├── raw_text.rs
│   │   │   └── showplan_tests.rs
│   │   └── docs.rs
│   ├── archify/
│   │   ├── animate.rs
│   │   ├── compiled.rs
│   │   ├── focus.rs
│   │   ├── mod.rs
│   │   └── motion.rs
│   ├── about.rs
│   ├── updates.rs
│   ├── onboarding.rs
│   ├── devtools.rs
│   ├── format.rs
│   ├── browser.rs
│   ├── agent_setup.rs
│   ├── drone.rs
│   ├── notebook.rs
│   ├── runbook.rs
│   ├── cells.rs
│   ├── workspace.rs
│   ├── references.rs
│   ├── token_usage.rs
│   ├── tool_names.rs
│   ├── item.rs
│   ├── node.rs
│   ├── tree.rs
│   ├── quick_open.rs
│   ├── discovery.rs
│   ├── exec.rs
│   ├── tests.rs
│   ├── store/
│   │   ├── form.rs
│   │   └── mod.rs
│   ├── transcript_find.rs
│   ├── diagrams/
│   │   ├── check.rs
│   │   ├── colours.rs
│   │   ├── style.rs
│   │   └── text.rs
│   ├── figures.rs
│   ├── html_engine/
│   │   ├── raster.rs
│   │   ├── takumi.rs
│   │   └── tests.rs
│   ├── html_engine.rs
│   ├── pictures.rs
│   ├── canvas.rs
│   ├── api/
│   │   ├── body.rs
│   │   ├── json.rs
│   │   ├── mod.rs
│   │   ├── tab.rs
│   │   └── widgets.rs
│   ├── connect.rs
│   ├── items.rs
│   ├── items_dialogs.rs
│   ├── providers.rs
│   ├── providers_page.rs
│   ├── pulls.rs
│   ├── items_edit.rs
│   ├── items_rows.rs
│   ├── teamsim/
│   │   └── bench.rs
│   ├── pack.rs
│   ├── route.rs
│   ├── notebook_charts.rs
│   └── notebook_widgets.rs
├── ui/
│   ├── mod.rs
│   ├── chat/
│   │   ├── mod.rs
│   │   └── sidebar.rs
│   ├── kit/
│   │   ├── controls.rs
│   │   ├── menu.rs
│   │   ├── mod.rs
│   │   ├── panel.rs
│   │   ├── canvas.rs
│   │   ├── overlay.rs
│   │   ├── files.rs
│   │   ├── settings.rs
│   │   ├── icons.rs
│   │   ├── ribbon.rs
│   │   ├── popover.rs
│   │   ├── blocks.rs
│   │   ├── colour.rs
│   │   ├── slider.rs
│   │   ├── quota.rs
│   │   ├── tree.rs
│   │   ├── strip.rs
│   │   └── scroll.rs
│   ├── editor.rs
│   ├── empty.rs
│   ├── explorer.rs
│   ├── rail.rs
│   ├── shell.rs
│   ├── status_bar.rs
│   ├── terminal.rs
│   ├── titlebar.rs
│   ├── project_menu.rs
│   ├── logs.rs
│   ├── agents/
│   │   ├── mod.rs
│   │   ├── column.rs
│   │   └── sidebar.rs
│   ├── board/
│   │   ├── detail.rs
│   │   ├── mod.rs
│   │   ├── form.rs
│   │   └── linked.rs
│   ├── dock/
│   │   ├── mod.rs
│   │   └── skin.rs
│   ├── viewer/
│   │   ├── diagram.rs
│   │   ├── diff.rs
│   │   ├── image.rs
│   │   ├── markdown.rs
│   │   ├── mod.rs
│   │   ├── scene.rs
│   │   ├── viewport.rs
│   │   ├── image_edit.rs
│   │   ├── web.rs
│   │   ├── md_options.rs
│   │   └── zoom_modal.rs
│   ├── sink/
│   │   ├── docs.rs
│   │   ├── mod.rs
│   │   ├── style.rs
│   │   ├── files.rs
│   │   ├── project.rs
│   │   ├── settings.rs
│   │   ├── messages.rs
│   │   ├── a2ui.rs
│   │   ├── script.rs
│   │   ├── teamsim.rs
│   │   └── ext_demo.rs
│   ├── file_picker.rs
│   ├── git/
│   │   ├── changes.rs
│   │   ├── diff.rs
│   │   ├── history.rs
│   │   ├── mod.rs
│   │   └── refs.rs
│   ├── settings.rs
│   ├── work.rs
│   ├── new_pane_menu.rs
│   ├── conversation/
│   │   ├── mod.rs
│   │   ├── info.rs
│   │   ├── find.rs
│   │   ├── fence.rs
│   │   ├── figure.rs
│   │   ├── canvas.rs
│   │   └── lineage.rs
│   ├── languages/
│   │   ├── csharp/
│   │   │   └── highlights.scm
│   │   └── swift/
│   │       └── highlights.scm
│   ├── search.rs
│   ├── file_dialog.rs
│   ├── ribbon.rs
│   ├── navigator.rs
│   ├── clone.rs
│   ├── outline.rs
│   ├── remote_connect.rs
│   ├── notifications.rs
│   ├── new_agent.rs
│   ├── a2ui.rs
│   ├── overflow_menu.rs
│   ├── tab_menu.rs
│   ├── remote_hosts.rs
│   ├── all_projects.rs
│   ├── tools.rs
│   ├── web_view.rs
│   ├── a2ui/
│   │   ├── path.rs
│   │   ├── registry.rs
│   │   ├── svg.rs
│   │   ├── chart.rs
│   │   ├── controls.rs
│   │   ├── display.rs
│   │   ├── icons.rs
│   │   ├── layout.rs
│   │   ├── table.rs
│   │   ├── text.rs
│   │   ├── tone.rs
│   │   └── tree.rs
│   ├── kb/
│   │   ├── mod.rs
│   │   ├── source_form.rs
│   │   └── password.rs
│   ├── help/
│   │   ├── mod.rs
│   │   └── unavailable.md
│   ├── teams/
│   │   ├── graph.rs
│   │   ├── mod.rs
│   │   ├── status.rs
│   │   └── tasks.rs
│   ├── acp_capabilities.rs
│   ├── feedback.rs
│   ├── new_project_menu.rs
│   ├── run_tool_menu.rs
│   ├── mark.rs
│   ├── size.rs
│   ├── themes.rs
│   ├── help_target.rs
│   ├── ident.rs
│   ├── policy.rs
│   ├── project_face.rs
│   ├── ask.rs
│   ├── new_mission.rs
│   ├── document.rs
│   ├── mission/
│   │   ├── full.rs
│   │   ├── menu.rs
│   │   ├── mod.rs
│   │   ├── panel.rs
│   │   ├── settings.rs
│   │   ├── wbs.rs
│   │   └── note.rs
│   ├── tasksrc.rs
│   ├── hidden_agents_menu.rs
│   ├── menus.rs
│   ├── catalog.rs
│   ├── db/
│   │   ├── cell_input.rs
│   │   ├── conn_form.rs
│   │   ├── explorer.rs
│   │   ├── grid.rs
│   │   ├── json.rs
│   │   ├── keys.rs
│   │   ├── mod.rs
│   │   ├── plan.rs
│   │   ├── results.rs
│   │   ├── settings.rs
│   │   ├── sql.rs
│   │   ├── table.rs
│   │   ├── activity.rs
│   │   ├── analyzer.rs
│   │   ├── copy.rs
│   │   ├── jobs.rs
│   │   ├── maintenance.rs
│   │   ├── object.rs
│   │   ├── pg_settings.rs
│   │   ├── plan_doc.rs
│   │   ├── roles.rs
│   │   ├── table_edit.rs
│   │   ├── table_props.rs
│   │   ├── tablespaces.rs
│   │   ├── utility.rs
│   │   ├── ms_props.rs
│   │   ├── ms_roles.rs
│   │   ├── admin.rs
│   │   ├── item.rs
│   │   ├── queries.rs
│   │   ├── analyzer/
│   │   │   ├── raw_text.rs
│   │   │   └── showplan.rs
│   │   └── docs.rs
│   ├── mdview/
│   │   ├── blockedit.rs
│   │   ├── blocks.rs
│   │   ├── events.rs
│   │   ├── fences.rs
│   │   ├── inline.rs
│   │   ├── minimap.rs
│   │   ├── mod.rs
│   │   ├── outline.rs
│   │   ├── prose.rs
│   │   ├── search.rs
│   │   ├── structure.rs
│   │   ├── sync.rs
│   │   ├── view.rs
│   │   ├── annotation.rs
│   │   ├── highlight.rs
│   │   ├── selection.rs
│   │   └── zoom.rs
│   ├── archify/
│   │   ├── agent.rs
│   │   ├── finder.rs
│   │   ├── lens.rs
│   │   ├── mod.rs
│   │   ├── paint.rs
│   │   ├── panels.rs
│   │   ├── settings.rs
│   │   ├── theme.rs
│   │   └── viewer.rs
│   ├── about.rs
│   ├── onboarding/
│   │   ├── flows.rs
│   │   ├── mod.rs
│   │   └── agent_setup.rs
│   ├── devtools.rs
│   ├── browser.rs
│   ├── browser_settings.rs
│   ├── tunnels.rs
│   ├── drone_modes.rs
│   ├── trust.rs
│   ├── cells/
│   │   ├── agent.rs
│   │   ├── keys.rs
│   │   ├── mod.rs
│   │   ├── output.rs
│   │   ├── zoom.rs
│   │   ├── settings.rs
│   │   ├── find.rs
│   │   ├── frame.rs
│   │   ├── list.rs
│   │   ├── minimap.rs
│   │   ├── navigator.rs
│   │   └── page.rs
│   ├── notebook/
│   │   ├── mod.rs
│   │   ├── actions.rs
│   │   ├── body.rs
│   │   ├── cell.rs
│   │   ├── chart.rs
│   │   ├── editing.rs
│   │   ├── find.rs
│   │   ├── header.rs
│   │   ├── menu.rs
│   │   ├── minimap.rs
│   │   ├── navigator.rs
│   │   ├── outputs.rs
│   │   ├── table.rs
│   │   └── widgets.rs
│   ├── runbook/
│   │   ├── mod.rs
│   │   ├── actions.rs
│   │   ├── body.rs
│   │   ├── cell.rs
│   │   ├── editing.rs
│   │   ├── header.rs
│   │   ├── menu.rs
│   │   ├── prose.rs
│   │   ├── runs.rs
│   │   ├── find.rs
│   │   ├── minimap.rs
│   │   ├── navigator.rs
│   │   └── settings.rs
│   ├── workspace.rs
│   ├── code_nav.rs
│   ├── references.rs
│   ├── agent_definitions.rs
│   ├── stats/
│   │   ├── mod.rs
│   │   ├── overview.rs
│   │   ├── overview_side.rs
│   │   ├── tokens.rs
│   │   └── kubiq_agent.rs
│   ├── item.rs
│   ├── discovery.rs
│   ├── exec.rs
│   ├── tests.rs
│   ├── store/
│   │   ├── conn_form.rs
│   │   ├── explorer.rs
│   │   ├── listing.rs
│   │   ├── mod.rs
│   │   ├── settings.rs
│   │   └── preview.rs
│   ├── api/
│   │   ├── dialogs.rs
│   │   ├── environment.rs
│   │   ├── explorer.rs
│   │   ├── mod.rs
│   │   ├── request.rs
│   │   ├── response.rs
│   │   ├── settings.rs
│   │   ├── tab.rs
│   │   ├── tables.rs
│   │   └── parts.rs
│   ├── items/
│   │   ├── board.rs
│   │   ├── body.rs
│   │   ├── browser.rs
│   │   ├── dialogs.rs
│   │   ├── list.rs
│   │   ├── mod.rs
│   │   ├── parts.rs
│   │   ├── preview.rs
│   │   ├── toolbar.rs
│   │   ├── compare.rs
│   │   └── properties.rs
│   ├── providers/
│   │   ├── dialogs.rs
│   │   ├── mod.rs
│   │   ├── page.rs
│   │   └── ways.rs
│   ├── pulls/
│   │   ├── draft.rs
│   │   ├── files.rs
│   │   ├── list.rs
│   │   ├── mod.rs
│   │   ├── overview.rs
│   │   └── threads.rs
│   ├── connect.rs
│   ├── spaces/
│   │   ├── canvas/
│   │   │   ├── draw.rs
│   │   │   ├── edges.rs
│   │   │   ├── mod.rs
│   │   │   └── node.rs
│   │   ├── kit/
│   │   │   ├── cards.rs
│   │   │   ├── diff.rs
│   │   │   ├── meter.rs
│   │   │   ├── mod.rs
│   │   │   ├── parts.rs
│   │   │   ├── steps.rs
│   │   │   ├── tests.rs
│   │   │   └── timeline.rs
│   │   ├── agent.rs
│   │   ├── code.rs
│   │   ├── dev.rs
│   │   ├── docks.rs
│   │   ├── element.rs
│   │   ├── html.rs
│   │   ├── hub.rs
│   │   ├── library.rs
│   │   ├── limits.rs
│   │   ├── manifest.rs
│   │   ├── metrics.rs
│   │   ├── mod.rs
│   │   ├── overlay.rs
│   │   ├── panels.rs
│   │   ├── results.rs
│   │   ├── running.rs
│   │   ├── settings.rs
│   │   ├── shell.rs
│   │   ├── stats.rs
│   │   ├── surface.rs
│   │   ├── tone.rs
│   │   ├── view.rs
│   │   ├── checks.rs
│   │   ├── tsx.rs
│   │   ├── places.rs
│   │   ├── pick.rs
│   │   ├── setup.rs
│   │   ├── step.rs
│   │   ├── front.rs
│   │   └── nsh.rs
│   └── engine.rs
├── lib.rs
├── theme.rs
├── web_export/
│   ├── assets.rs
│   ├── mod.rs
│   ├── routes.rs
│   ├── server.rs
│   ├── bridge.rs
│   ├── archive.rs
│   └── canvas_tests.rs
├── app/
│   ├── agents.rs      agents, conversations and the new-agent menu
│   ├── board.rs       the task board and the jumps out of it
│   ├── boot.rs        `for_project` — the constructor that opens the bus and builds a window
│   ├── chat.rs        chat, diagrams and viewports
│   ├── editor.rs      open files, tabs and saving
│   ├── explorer.rs    explorer rows, menus and file opening
│   ├── git.rs         the git view and project search
│   ├── mod.rs         `AppState`, `OpenProject`, `PaneState`, `BusHub`, the free window functions and the key bindings
│   ├── panels.rs      the dock: settling mode, layout, visibility and placement
│   ├── picker.rs      the file picker and the log panel
│   ├── policy.rs      the sandbox policy list, editor, import and clone
│   ├── projects.rs    add, edit and close a project; preference persistence
│   ├── settings.rs    the settings overlay and harness login
│   ├── shell.rs       project lifecycle, chrome and menus, rail mode, font and zoom, the `Render` impl
│   ├── sink.rs        the kitchen sink's setters
│   ├── wire.rs        `receive()`, the pane and terminal calls, focus drains
│   ├── vim.rs
│   ├── nav.rs
│   ├── clone.rs
│   ├── stats.rs
│   ├── capture.rs
│   ├── tour.rs        the `KUBIQ_TOUR` screenshot tour
│   ├── clipboard.rs
│   ├── host_browse.rs
│   ├── hosts.rs
│   ├── image_edit.rs
│   ├── remote_connect.rs
│   ├── notifications.rs
│   ├── new_agent.rs
│   ├── host_secrets.rs
│   ├── remote_hosts.rs
│   ├── web_panel.rs
│   ├── ssh_connect.rs
│   ├── kb.rs
│   ├── feedback.rs
│   ├── help.rs
│   ├── teams.rs
│   ├── mark.rs
│   ├── size.rs
│   ├── themes.rs
│   ├── teams_span.rs
│   ├── ask.rs
│   ├── plan.rs
│   ├── new_mission.rs
│   ├── mission.rs
│   ├── tasksrc.rs
│   ├── catalog.rs
│   ├── db/
│   │   ├── explorer.rs
│   │   ├── mod.rs
│   │   ├── settings.rs
│   │   ├── sql.rs
│   │   ├── table.rs
│   │   ├── activity.rs
│   │   ├── analyzer.rs
│   │   ├── copy.rs
│   │   ├── maintenance.rs
│   │   ├── object.rs
│   │   ├── pg_settings.rs
│   │   ├── roles.rs
│   │   ├── table_props.rs
│   │   ├── tablespaces.rs
│   │   ├── utility.rs
│   │   ├── ms_props.rs
│   │   ├── ms_roles.rs
│   │   ├── admin.rs
│   │   ├── item.rs
│   │   ├── queries.rs
│   │   └── docs.rs
│   ├── unix_connect.rs
│   ├── about.rs
│   ├── updates.rs
│   ├── help_images.rs
│   ├── onboarding.rs
│   ├── devtools.rs
│   ├── browser.rs
│   ├── remote_tools.rs
│   ├── tunnels.rs
│   ├── agent_setup.rs
│   ├── drone_modes.rs
│   ├── notebook.rs
│   ├── runbook.rs
│   ├── workspace.rs
│   ├── code_nav.rs
│   ├── publish.rs
│   ├── share.rs
│   ├── extension.rs
│   ├── quick_open.rs
│   ├── place.rs       the return to a project and rail mode: displayed tabs and keyboard
│   ├── present.rs     the browser's full screen presentation
│   ├── discovery.rs
│   ├── exec.rs
│   ├── tests.rs
│   ├── store.rs
│   ├── figures.rs
│   ├── canvas.rs
│   ├── api/
│   │   ├── mod.rs
│   │   ├── settings.rs
│   │   ├── tab.rs
│   │   └── widgets.rs
│   ├── connect.rs
│   ├── items.rs
│   ├── items_dialogs.rs
│   ├── items_verbs.rs
│   ├── providers.rs
│   ├── providers_page.rs
│   ├── pulls.rs
│   ├── items_edit.rs
│   ├── spaces.rs
│   ├── space_picture.rs
│   ├── browser/
│   │   └── space.rs
│   ├── kubiq_agent.rs
│   └── notebook_outputs.rs
├── version.rs
├── ext/
│   ├── id.rs
│   ├── ids.rs
│   ├── mod.rs
│   ├── registry.rs
│   ├── settings.rs
│   ├── rail.rs
│   ├── menu.rs
│   ├── runner.rs
│   ├── viewer.rs
│   ├── origin.rs
│   ├── drone.rs
│   ├── remote.rs
│   ├── titlebar.rs
│   ├── db_admin.rs
│   ├── message.rs
│   ├── panel.rs
│   ├── facet.rs
│   └── connector.rs
└── devtools/
    ├── codec.rs
    ├── detect.rs
    ├── diff.rs
    ├── hash.rs
    ├── jwt.rs
    ├── lorem.rs
    ├── mod.rs
    ├── time.rs
    └── uuids.rs

crates/kubiq-app/src/
├── main.rs            three lines: `run(Boot::default())`
├── lib.rs             `Stores`, `Boot` and `run(boot)` — the whole boot sequence, and the only crate that names both halves
└── handoff.rs
```

<!-- generated:end tree -->

<!-- generated:begin anchors -->

## File to document

Every file a document names in its `code_anchors` frontmatter, inverted: change this file, and check
the documents in its row.

| File | Documents |
|---|---|
| `.claude/excalidraw.py` | [`diagram-format.md`](./diagram-format.md) |
| `.github/workflows/create-release.yml` | [`operations.md`](./operations.md) |
| `.github/workflows/postgres-live.yml` | [`operations.md`](./operations.md) |
| `.github/workflows/release-linux.yml` | [`operations.md`](./operations.md) |
| `.github/workflows/release-macos.yml` | [`operations.md`](./operations.md) |
| `.github/workflows/release-windows.yml` | [`operations.md`](./operations.md) |
| `Cargo.toml` | [`project-structure.md`](./project-structure.md) |
| `Justfile` | [`operations.md`](./operations.md) |
| `_devops/scripts/bundle-version.ps1` | [`operations.md`](./operations.md) |
| `_devops/scripts/bundle-version.sh` | [`operations.md`](./operations.md) |
| `_devops/scripts/channel-manifest.py` | [`operations.md`](./operations.md) |
| `_devops/windows/kubiq.iss` | [`operations.md`](./operations.md) |
| `_tools/Info.plist` | [`operations.md`](./operations.md) |
| `_tools/canvas-walls.mjs` | [`operations.md`](./operations.md) |
| `_tools/docs.py` | [`operations.md`](./operations.md) |
| `_tools/drone.py` | [`features/drone.md`](../features/drone.md), [`operations.md`](./operations.md) |
| `_tools/dump.py` | [`operations.md`](./operations.md) |
| `_tools/helpbundle.py` | [`help/coverage.md`](../help/coverage.md), [`help/images.md`](../help/images.md), [`help/structure.md`](../help/structure.md), [`help/style.md`](../help/style.md), [`operations.md`](./operations.md), [`wip/help.md`](../wip/help.md) |
| `_tools/icns.py` | [`operations.md`](./operations.md), [`project-structure.md`](./project-structure.md) |
| `_tools/icons.py` | [`help/images.md`](../help/images.md), [`ui-and-design.md`](./ui-and-design.md) |
| `_tools/licenses.py` | [`operations.md`](./operations.md) |
| `_tools/teamsim/FORMAT.md` | [`features/workbench-sink.md`](../features/workbench-sink.md), [`inbox/completed/teams-layout-spike.md`](../inbox/completed/teams-layout-spike.md) |
| `_tools/teamsim/algos.py` | [`inbox/completed/teams-layout-spike.md`](../inbox/completed/teams-layout-spike.md) |
| `_tools/teamsim/shapes.py` | [`inbox/completed/teams-layout-spike.md`](../inbox/completed/teams-layout-spike.md) |
| `_tools/ux-shots.py` | [`operations.md`](./operations.md) |
| `_tools/webassets.py` | [`operations.md`](./operations.md) |
| `assets/icons/icons.yaml` | [`ui-and-design.md`](./ui-and-design.md) |
| `crates/agent-manager/examples/confined_shell_probe.rs` | [`agent-manager.md`](./agent-manager.md) |
| `crates/agent-manager/src/account.rs` | [`inbox/completed/claude-auth-problem.md`](../inbox/completed/claude-auth-problem.md) |
| `crates/agent-manager/src/credentials/mod.rs` | [`inbox/completed/claude-auth-problem.md`](../inbox/completed/claude-auth-problem.md), [`agent-manager.md`](./agent-manager.md) |
| `crates/agent-manager/src/harness/claude.rs` | [`inbox/completed/agent-setup.md`](../inbox/completed/agent-setup.md), [`inbox/completed/claude-auth-problem.md`](../inbox/completed/claude-auth-problem.md), [`agent-manager.md`](./agent-manager.md) |
| `crates/agent-manager/src/harness/mod.rs` | [`inbox/completed/agent-setup.md`](../inbox/completed/agent-setup.md), [`inbox/completed/agent-vocabulary.md`](../inbox/completed/agent-vocabulary.md), [`inbox/completed/claude-auth-problem.md`](../inbox/completed/claude-auth-problem.md), [`agent-manager.md`](./agent-manager.md) |
| `crates/agent-manager/src/harness/registry.rs` | [`agent-manager.md`](./agent-manager.md) |
| `crates/agent-manager/src/harness_agents.rs` | [`agent-manager.md`](./agent-manager.md) |
| `crates/agent-manager/src/io/acp.rs` | [`agent-manager.md`](./agent-manager.md) |
| `crates/agent-manager/src/io/acp_caps.rs` | [`agent-manager.md`](./agent-manager.md) |
| `crates/agent-manager/src/io/acp_client.rs` | [`inbox/partial/hitl-registered-dialogs.md`](../inbox/partial/hitl-registered-dialogs.md), [`agent-manager.md`](./agent-manager.md) |
| `crates/agent-manager/src/io/jsonl.rs` | [`inbox/completed/agent-setup.md`](../inbox/completed/agent-setup.md), [`inbox/completed/subagent-status-dictionaries-and-hexagon.md`](../inbox/completed/subagent-status-dictionaries-and-hexagon.md), [`inbox/partial/hitl-registered-dialogs.md`](../inbox/partial/hitl-registered-dialogs.md) |
| `crates/agent-manager/src/io/mod.rs` | [`agent-manager.md`](./agent-manager.md) |
| `crates/agent-manager/src/io/model.rs` | [`inbox/completed/agent-setup.md`](../inbox/completed/agent-setup.md) |
| `crates/agent-manager/src/io/structured.rs` | [`agent-manager.md`](./agent-manager.md), [`operations.md`](./operations.md) |
| `crates/agent-manager/src/isolate.rs` | [`inbox/completed/agent-setup.md`](../inbox/completed/agent-setup.md), [`inbox/completed/agent-vocabulary.md`](../inbox/completed/agent-vocabulary.md), [`inbox/completed/claude-auth-problem.md`](../inbox/completed/claude-auth-problem.md), [`agent-manager.md`](./agent-manager.md), [`operations.md`](./operations.md) |
| `crates/agent-manager/src/lib.rs` | [`agent-manager.md`](./agent-manager.md) |
| `crates/agent-manager/src/main.rs` | [`agent-manager.md`](./agent-manager.md) |
| `crates/agent-manager/src/mcp/oauth/bridge.rs` | [`agent-manager.md`](./agent-manager.md) |
| `crates/agent-manager/src/mcp/oauth/mod.rs` | [`agent-manager.md`](./agent-manager.md) |
| `crates/agent-manager/src/mcp/oauth/relay.rs` | [`agent-manager.md`](./agent-manager.md) |
| `crates/agent-manager/src/overlay.rs` | [`inbox/completed/claude-auth-problem.md`](../inbox/completed/claude-auth-problem.md) |
| `crates/agent-manager/src/policy.rs` | [`agent-manager.md`](./agent-manager.md) |
| `crates/agent-manager/src/profile.rs` | [`inbox/completed/agent-setup.md`](../inbox/completed/agent-setup.md), [`agent-manager.md`](./agent-manager.md) |
| `crates/agent-manager/src/provision.rs` | [`inbox/completed/claude-auth-problem.md`](../inbox/completed/claude-auth-problem.md), [`agent-manager.md`](./agent-manager.md) |
| `crates/agent-manager/src/quota.rs` | [`agent-manager.md`](./agent-manager.md) |
| `crates/agent-manager/src/resolve.rs` | [`inbox/completed/agent-setup.md`](../inbox/completed/agent-setup.md), [`agent-manager.md`](./agent-manager.md) |
| `crates/agent-manager/src/run.rs` | [`inbox/completed/claude-auth-problem.md`](../inbox/completed/claude-auth-problem.md) |
| `crates/agent-manager/src/session.rs` | [`features/sessions-and-workspaces.md`](../features/sessions-and-workspaces.md), [`inbox/completed/agent-setup.md`](../inbox/completed/agent-setup.md), [`agent-manager.md`](./agent-manager.md) |
| `crates/agent-manager/src/spec.rs` | [`agent-manager.md`](./agent-manager.md) |
| `crates/kubiq-app/Cargo.toml` | [`inbox/completed/web-panel-phase6.md`](../inbox/completed/web-panel-phase6.md), [`project-structure.md`](./project-structure.md) |
| `crates/kubiq-app/build.rs` | [`operations.md`](./operations.md) |
| `crates/kubiq-app/res/kubiq-app.rc` | [`operations.md`](./operations.md) |
| `crates/kubiq-app/src/handoff.rs` | [`operations.md`](./operations.md) |
| `crates/kubiq-app/src/lib.rs` | [`features/drone.md`](../features/drone.md), [`features/logs.md`](../features/logs.md), [`agent-manager.md`](./agent-manager.md), [`architecture.md`](./architecture.md), [`operations.md`](./operations.md) |
| `crates/kubiq-app/src/main.rs` | [`architecture.md`](./architecture.md) |
| `crates/kubiq-cells/src/lib.rs` | [`features/workbench-cells.md`](../features/workbench-cells.md) |
| `crates/kubiq-cells/src/process.rs` | [`features/workbench-cells.md`](../features/workbench-cells.md), [`features/workbench-db-advanced.md`](../features/workbench-db-advanced.md) |
| `crates/kubiq-code/src/project.rs` | [`indexing.md`](./indexing.md) |
| `crates/kubiq-db/src/admin.rs` | [`features/workbench-db-advanced.md`](../features/workbench-db-advanced.md) |
| `crates/kubiq-db/src/conn/cosmos.rs` | [`features/workbench-db.md`](../features/workbench-db.md) |
| `crates/kubiq-db/src/conn/mongo.rs` | [`features/workbench-db.md`](../features/workbench-db.md) |
| `crates/kubiq-db/src/dbml.rs` | [`features/workbench-db.md`](../features/workbench-db.md) |
| `crates/kubiq-db/src/doc.rs` | [`features/workbench-db.md`](../features/workbench-db.md) |
| `crates/kubiq-db/src/driver/cosmos.rs` | [`features/workbench-db.md`](../features/workbench-db.md) |
| `crates/kubiq-db/src/driver/doc.rs` | [`features/workbench-db.md`](../features/workbench-db.md) |
| `crates/kubiq-db/src/driver/mod.rs` | [`features/workbench-db.md`](../features/workbench-db.md) |
| `crates/kubiq-db/src/driver/mongo.rs` | [`features/workbench-db.md`](../features/workbench-db.md) |
| `crates/kubiq-db/src/driver/mssql.rs` | [`features/workbench-db-advanced.md`](../features/workbench-db-advanced.md) |
| `crates/kubiq-db/src/driver/mssql/activity.rs` | [`features/workbench-db-advanced.md`](../features/workbench-db-advanced.md) |
| `crates/kubiq-db/src/driver/mssql/principals.rs` | [`features/workbench-db-advanced.md`](../features/workbench-db-advanced.md) |
| `crates/kubiq-db/src/driver/mssql/props.rs` | [`features/workbench-db-advanced.md`](../features/workbench-db-advanced.md) |
| `crates/kubiq-db/src/driver/postgres.rs` | [`features/workbench-db-advanced.md`](../features/workbench-db-advanced.md) |
| `crates/kubiq-db/src/driver/postgres/copy.rs` | [`features/workbench-db-advanced.md`](../features/workbench-db-advanced.md) |
| `crates/kubiq-db/src/driver/postgres/notice.rs` | [`features/workbench-db-advanced.md`](../features/workbench-db-advanced.md) |
| `crates/kubiq-db/src/driver/postgres/objects.rs` | [`features/workbench-db-advanced.md`](../features/workbench-db-advanced.md) |
| `crates/kubiq-db/src/driver/postgres/props.rs` | [`features/workbench-db-advanced.md`](../features/workbench-db-advanced.md) |
| `crates/kubiq-db/src/driver/structure.rs` | [`features/workbench-db.md`](../features/workbench-db.md) |
| `crates/kubiq-db/src/edit.rs` | [`features/workbench-db.md`](../features/workbench-db.md) |
| `crates/kubiq-db/src/lib.rs` | [`features/workbench-db.md`](../features/workbench-db.md) |
| `crates/kubiq-db/src/mssql/change.rs` | [`features/workbench-db-advanced.md`](../features/workbench-db-advanced.md) |
| `crates/kubiq-db/src/mssql/ddl.rs` | [`features/workbench-db-advanced.md`](../features/workbench-db-advanced.md) |
| `crates/kubiq-db/src/mssql/mod.rs` | [`features/workbench-db-advanced.md`](../features/workbench-db-advanced.md) |
| `crates/kubiq-db/src/mssql/plan/findings.rs` | [`features/workbench-db-plan.md`](../features/workbench-db-plan.md) |
| `crates/kubiq-db/src/mssql/plan/mod.rs` | [`features/workbench-db-plan.md`](../features/workbench-db-plan.md) |
| `crates/kubiq-db/src/mssql/plan/redact.rs` | [`features/workbench-db-plan.md`](../features/workbench-db-plan.md) |
| `crates/kubiq-db/src/mssql/version.rs` | [`features/workbench-db-advanced.md`](../features/workbench-db-advanced.md) |
| `crates/kubiq-db/src/pg/acl.rs` | [`features/workbench-db-advanced.md`](../features/workbench-db-advanced.md) |
| `crates/kubiq-db/src/pg/change.rs` | [`features/workbench-db-advanced.md`](../features/workbench-db-advanced.md) |
| `crates/kubiq-db/src/pg/copy.rs` | [`features/workbench-db-advanced.md`](../features/workbench-db-advanced.md) |
| `crates/kubiq-db/src/pg/ddl.rs` | [`features/workbench-db-advanced.md`](../features/workbench-db-advanced.md) |
| `crates/kubiq-db/src/pg/dump.rs` | [`features/workbench-db-advanced.md`](../features/workbench-db-advanced.md) |
| `crates/kubiq-db/src/pg/maintenance.rs` | [`features/workbench-db-advanced.md`](../features/workbench-db-advanced.md) |
| `crates/kubiq-db/src/pg/mod.rs` | [`features/workbench-db-advanced.md`](../features/workbench-db-advanced.md) |
| `crates/kubiq-db/src/pg/objects.rs` | [`features/workbench-db-advanced.md`](../features/workbench-db-advanced.md) |
| `crates/kubiq-db/src/pg/plan/answer.rs` | [`features/workbench-db-plan.md`](../features/workbench-db-plan.md) |
| `crates/kubiq-db/src/pg/plan/compare.rs` | [`features/workbench-db-plan.md`](../features/workbench-db-plan.md) |
| `crates/kubiq-db/src/pg/plan/hypo.rs` | [`features/workbench-db-plan.md`](../features/workbench-db-plan.md) |
| `crates/kubiq-db/src/pg/plan/mod.rs` | [`features/workbench-db-plan.md`](../features/workbench-db-plan.md) |
| `crates/kubiq-db/src/pg/plan/redact.rs` | [`features/workbench-db-plan.md`](../features/workbench-db-plan.md) |
| `crates/kubiq-db/src/pg/scram.rs` | [`features/workbench-db-advanced.md`](../features/workbench-db-advanced.md) |
| `crates/kubiq-db/src/pg/version.rs` | [`features/workbench-db-advanced.md`](../features/workbench-db-advanced.md) |
| `crates/kubiq-db/src/sql/readonly.rs` | [`features/workbench-db.md`](../features/workbench-db.md) |
| `crates/kubiq-draw/src/drawio.rs` | [`features/workbench-ide.md`](../features/workbench-ide.md) |
| `crates/kubiq-draw/src/excalidraw.rs` | [`features/workbench-ide.md`](../features/workbench-ide.md) |
| `crates/kubiq-draw/src/model.rs` | [`features/workbench-ide.md`](../features/workbench-ide.md) |
| `crates/kubiq-drone/Cargo.toml` | [`project-structure.md`](./project-structure.md) |
| `crates/kubiq-drone/src/held.rs` | [`features/drone.md`](../features/drone.md) |
| `crates/kubiq-drone/src/lib.rs` | [`features/drone.md`](../features/drone.md), [`inbox/completed/drone.md`](../inbox/completed/drone.md), [`architecture.md`](./architecture.md) |
| `crates/kubiq-drone/src/linger.rs` | [`features/drone.md`](../features/drone.md) |
| `crates/kubiq-drone/src/main.rs` | [`features/drone.md`](../features/drone.md) |
| `crates/kubiq-drone/src/relay.rs` | [`features/drone.md`](../features/drone.md) |
| `crates/kubiq-drone/src/scrollback.rs` | [`features/drone.md`](../features/drone.md) |
| `crates/kubiq-drone/src/search.rs` | [`features/drone.md`](../features/drone.md), [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq-drone/src/socket.rs` | [`features/drone.md`](../features/drone.md) |
| `crates/kubiq-drone/src/state.rs` | [`features/drone.md`](../features/drone.md) |
| `crates/kubiq-drone/src/tunnel.rs` | [`features/drone.md`](../features/drone.md), [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq-host/Cargo.toml` | [`inbox/completed/drone.md`](../inbox/completed/drone.md), [`agent-manager.md`](./agent-manager.md), [`architecture.md`](./architecture.md), [`operations.md`](./operations.md), [`project-structure.md`](./project-structure.md) |
| `crates/kubiq-host/src/agent.rs` | [`features/sessions-and-workspaces.md`](../features/sessions-and-workspaces.md), [`inbox/completed/agent-login-note.md`](../inbox/completed/agent-login-note.md), [`inbox/completed/agent-setup.md`](../inbox/completed/agent-setup.md), [`inbox/completed/claude-auth-problem.md`](../inbox/completed/claude-auth-problem.md), [`agent-manager.md`](./agent-manager.md) |
| `crates/kubiq-host/src/api/mod.rs` | [`features/workbench-api.md`](../features/workbench-api.md) |
| `crates/kubiq-host/src/api/scope.rs` | [`features/workbench-api.md`](../features/workbench-api.md) |
| `crates/kubiq-host/src/api/send.rs` | [`features/workbench-api.md`](../features/workbench-api.md) |
| `crates/kubiq-host/src/armed.rs` | [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq-host/src/ask.rs` | [`inbox/partial/hitl-registered-dialogs.md`](../inbox/partial/hitl-registered-dialogs.md), [`agent-manager.md`](./agent-manager.md), [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq-host/src/assist/api.rs` | [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq-host/src/assist/mod.rs` | [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq-host/src/assist/providers.rs` | [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq-host/src/assist/stub.rs` | [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq-host/src/assist/subject.rs` | [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq-host/src/browser.rs` | [`architecture.md`](./architecture.md), [`project-structure.md`](./project-structure.md), [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq-host/src/canvas/mod.rs` | [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq-host/src/canvas/page.rs` | [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq-host/src/canvas/runs.rs` | [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq-host/src/canvas/save.rs` | [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq-host/src/canvas/store.rs` | [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq-host/src/carrier.rs` | [`features/drone.md`](../features/drone.md), [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq-host/src/catalog.rs` | [`agent-manager.md`](./agent-manager.md) |
| `crates/kubiq-host/src/cells.rs` | [`features/workbench-cells.md`](../features/workbench-cells.md) |
| `crates/kubiq-host/src/cli_shortcut.rs` | [`features/workbench.md`](../features/workbench.md) |
| `crates/kubiq-host/src/connectors/app.rs` | [`features/connectors.md`](../features/connectors.md), [`inbox/completed/clone-a-project.md`](../inbox/completed/clone-a-project.md) |
| `crates/kubiq-host/src/connectors/az.rs` | [`features/connectors.md`](../features/connectors.md) |
| `crates/kubiq-host/src/connectors/flow.rs` | [`features/connectors.md`](../features/connectors.md) |
| `crates/kubiq-host/src/connectors/mod.rs` | [`features/connectors.md`](../features/connectors.md) |
| `crates/kubiq-host/src/connectors/own.rs` | [`features/connectors.md`](../features/connectors.md) |
| `crates/kubiq-host/src/connectors/providers.rs` | [`features/connectors.md`](../features/connectors.md) |
| `crates/kubiq-host/src/connectors/refresh.rs` | [`features/connectors.md`](../features/connectors.md) |
| `crates/kubiq-host/src/connectors/store.rs` | [`features/connectors.md`](../features/connectors.md), [`inbox/completed/db-explorer.md`](../inbox/completed/db-explorer.md) |
| `crates/kubiq-host/src/connectors/tls.rs` | [`features/connectors.md`](../features/connectors.md) |
| `crates/kubiq-host/src/conversation.rs` | [`features/sessions-and-workspaces.md`](../features/sessions-and-workspaces.md), [`inbox/completed/subagent-status-dictionaries-and-hexagon.md`](../inbox/completed/subagent-status-dictionaries-and-hexagon.md), [`agent-manager.md`](./agent-manager.md), [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq-host/src/conversation_record.rs` | [`features/sessions-and-workspaces.md`](../features/sessions-and-workspaces.md), [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq-host/src/coordinator.rs` | [`features/panes-and-terminals.md`](../features/panes-and-terminals.md), [`features/sessions-and-workspaces.md`](../features/sessions-and-workspaces.md), [`features/stats.md`](../features/stats.md), [`features/workbench-tasks.md`](../features/workbench-tasks.md), [`inbox/completed/agent-setup.md`](../inbox/completed/agent-setup.md), [`inbox/completed/agent-vocabulary.md`](../inbox/completed/agent-vocabulary.md), [`inbox/completed/claude-auth-problem.md`](../inbox/completed/claude-auth-problem.md), [`inbox/completed/web-panel-phase3.md`](../inbox/completed/web-panel-phase3.md), [`agent-manager.md`](./agent-manager.md), [`architecture.md`](./architecture.md), [`indexing.md`](./indexing.md), [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq-host/src/data/agent.rs` | [`features/workbench-db.md`](../features/workbench-db.md) |
| `crates/kubiq-host/src/db/agent.rs` | [`features/workbench-db.md`](../features/workbench-db.md) |
| `crates/kubiq-host/src/db/copy.rs` | [`features/workbench-db-advanced.md`](../features/workbench-db-advanced.md) |
| `crates/kubiq-host/src/db/docs.rs` | [`features/workbench-db.md`](../features/workbench-db.md) |
| `crates/kubiq-host/src/db/editors.rs` | [`features/workbench-db.md`](../features/workbench-db.md) |
| `crates/kubiq-host/src/db/jobs.rs` | [`features/workbench-db.md`](../features/workbench-db.md) |
| `crates/kubiq-host/src/db/maintenance.rs` | [`features/workbench-db-advanced.md`](../features/workbench-db-advanced.md) |
| `crates/kubiq-host/src/db/mod.rs` | [`features/workbench-db.md`](../features/workbench-db.md) |
| `crates/kubiq-host/src/db/queries.rs` | [`features/workbench-db.md`](../features/workbench-db.md) |
| `crates/kubiq-host/src/db/reach.rs` | [`features/workbench-db-advanced.md`](../features/workbench-db-advanced.md) |
| `crates/kubiq-host/src/db/secrets.rs` | [`features/workbench-db.md`](../features/workbench-db.md) |
| `crates/kubiq-host/src/db/session.rs` | [`features/workbench-db.md`](../features/workbench-db.md) |
| `crates/kubiq-host/src/db/store.rs` | [`features/workbench-db.md`](../features/workbench-db.md) |
| `crates/kubiq-host/src/db/tunnel.rs` | [`features/workbench-db.md`](../features/workbench-db.md) |
| `crates/kubiq-host/src/db/utility.rs` | [`features/workbench-db-advanced.md`](../features/workbench-db-advanced.md) |
| `crates/kubiq-host/src/drone_modes.rs` | [`features/drone.md`](../features/drone.md), [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq-host/src/env_resolver.rs` | [`features/workbench-cells.md`](../features/workbench-cells.md) |
| `crates/kubiq-host/src/environment.rs` | [`agent-manager.md`](./agent-manager.md), [`operations.md`](./operations.md) |
| `crates/kubiq-host/src/exec/mod.rs` | [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq-host/src/exec/store.rs` | [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq-host/src/ext.rs` | [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq-host/src/feedback/api.rs` | [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq-host/src/feedback/issues.rs` | [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq-host/src/feedback/keychain.rs` | [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq-host/src/feedback/mod.rs` | [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq-host/src/figures/illustrator.rs` | [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq-host/src/figures/mod.rs` | [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq-host/src/figures/placing.rs` | [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq-host/src/files/diff.rs` | [`architecture.md`](./architecture.md), [`version-control.md`](./version-control.md) |
| `crates/kubiq-host/src/files/ignored.rs` | [`version-control.md`](./version-control.md) |
| `crates/kubiq-host/src/files/mod.rs` | [`inbox/completed/web-panel-phase6.md`](../inbox/completed/web-panel-phase6.md), [`architecture.md`](./architecture.md) |
| `crates/kubiq-host/src/git/auth.rs` | [`version-control.md`](./version-control.md) |
| `crates/kubiq-host/src/git/graph.rs` | [`version-control.md`](./version-control.md) |
| `crates/kubiq-host/src/git/history.rs` | [`version-control.md`](./version-control.md) |
| `crates/kubiq-host/src/git/mod.rs` | [`architecture.md`](./architecture.md), [`version-control.md`](./version-control.md) |
| `crates/kubiq-host/src/git/nested.rs` | [`version-control.md`](./version-control.md) |
| `crates/kubiq-host/src/git/observe.rs` | [`architecture.md`](./architecture.md), [`version-control.md`](./version-control.md) |
| `crates/kubiq-host/src/git/worktree.rs` | [`version-control.md`](./version-control.md) |
| `crates/kubiq-host/src/git/write.rs` | [`version-control.md`](./version-control.md) |
| `crates/kubiq-host/src/harness_agents.rs` | [`agent-manager.md`](./agent-manager.md) |
| `crates/kubiq-host/src/history.rs` | [`features/sessions-and-workspaces.md`](../features/sessions-and-workspaces.md) |
| `crates/kubiq-host/src/index/admit.rs` | [`indexing.md`](./indexing.md) |
| `crates/kubiq-host/src/index/ceiling.rs` | [`indexing.md`](./indexing.md) |
| `crates/kubiq-host/src/index/mod.rs` | [`indexing.md`](./indexing.md) |
| `crates/kubiq-host/src/index/symbols.rs` | [`indexing.md`](./indexing.md) |
| `crates/kubiq-host/src/index/text.rs` | [`indexing.md`](./indexing.md) |
| `crates/kubiq-host/src/kb/mod.rs` | [`architecture.md`](./architecture.md), [`project-structure.md`](./project-structure.md), [`wip/kb.md`](../wip/kb.md) |
| `crates/kubiq-host/src/kb/ops.rs` | [`wip/kb.md`](../wip/kb.md) |
| `crates/kubiq-host/src/kb/store.rs` | [`wip/kb.md`](../wip/kb.md) |
| `crates/kubiq-host/src/kb/sync.rs` | [`wip/kb.md`](../wip/kb.md) |
| `crates/kubiq-host/src/kb/vault.rs` | [`wip/kb.md`](../wip/kb.md) |
| `crates/kubiq-host/src/lib.rs` | [`architecture.md`](./architecture.md), [`project-structure.md`](./project-structure.md) |
| `crates/kubiq-host/src/links.rs` | [`architecture.md`](./architecture.md) |
| `crates/kubiq-host/src/mcp/ask.rs` | [`inbox/partial/hitl-registered-dialogs.md`](../inbox/partial/hitl-registered-dialogs.md), [`agent-manager.md`](./agent-manager.md), [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq-host/src/mcp/auth.rs` | [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq-host/src/mcp/browser.rs` | [`architecture.md`](./architecture.md), [`project-structure.md`](./project-structure.md), [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq-host/src/mcp/browser/space.rs` | [`features/workbench-spaces.md`](../features/workbench-spaces.md) |
| `crates/kubiq-host/src/mcp/canvas.rs` | [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq-host/src/mcp/catalogue.rs` | [`features/workbench-tasks.md`](../features/workbench-tasks.md), [`inbox/completed/drone.md`](../inbox/completed/drone.md), [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq-host/src/mcp/code_nav.rs` | [`indexing.md`](./indexing.md), [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq-host/src/mcp/ext.rs` | [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq-host/src/mcp/figure.rs` | [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq-host/src/mcp/format.rs` | [`features/workbench-spaces.md`](../features/workbench-spaces.md) |
| `crates/kubiq-host/src/mcp/help.rs` | [`wip/help.md`](../wip/help.md) |
| `crates/kubiq-host/src/mcp/kb.rs` | [`wip/kb.md`](../wip/kb.md) |
| `crates/kubiq-host/src/mcp/mission.rs` | [`features/workbench-tasks.md`](../features/workbench-tasks.md), [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq-host/src/mcp/mod.rs` | [`agent-manager.md`](./agent-manager.md), [`architecture.md`](./architecture.md) |
| `crates/kubiq-host/src/mcp/notebook.rs` | [`features/workbench-cells.md`](../features/workbench-cells.md) |
| `crates/kubiq-host/src/mcp/plan.rs` | [`features/workbench-tasks.md`](../features/workbench-tasks.md), [`architecture.md`](./architecture.md), [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq-host/src/mcp/proxy.rs` | [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq-host/src/mcp/registry.rs` | [`features/workbench-tasks.md`](../features/workbench-tasks.md), [`inbox/completed/drone.md`](../inbox/completed/drone.md), [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq-host/src/mcp/relay.rs` | [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq-host/src/mcp/remote.rs` | [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq-host/src/mcp/runbook.rs` | [`features/workbench-runbooks.md`](../features/workbench-runbooks.md) |
| `crates/kubiq-host/src/mcp/server.rs` | [`inbox/completed/drone.md`](../inbox/completed/drone.md), [`agent-manager.md`](./agent-manager.md) |
| `crates/kubiq-host/src/mcp/sign_in.rs` | [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq-host/src/mcp/space_channel.rs` | [`features/workbench-spaces.md`](../features/workbench-spaces.md) |
| `crates/kubiq-host/src/mcp/space_user.rs` | [`features/workbench-spaces.md`](../features/workbench-spaces.md) |
| `crates/kubiq-host/src/mcp/spaces.rs` | [`features/workbench-spaces.md`](../features/workbench-spaces.md) |
| `crates/kubiq-host/src/mcp/sql/confirm.rs` | [`features/workbench-db.md`](../features/workbench-db.md) |
| `crates/kubiq-host/src/mcp/sql/copy.rs` | [`features/workbench-db-advanced.md`](../features/workbench-db-advanced.md) |
| `crates/kubiq-host/src/mcp/sql/docs.rs` | [`features/workbench-db.md`](../features/workbench-db.md) |
| `crates/kubiq-host/src/mcp/sql/plan_tools.rs` | [`features/workbench-db-plan.md`](../features/workbench-db-plan.md) |
| `crates/kubiq-host/src/mcp/sql/plans.rs` | [`features/workbench-db-plan.md`](../features/workbench-db-plan.md) |
| `crates/kubiq-host/src/mcp/sql/space.rs` | [`features/workbench-spaces.md`](../features/workbench-spaces.md) |
| `crates/kubiq-host/src/mcp/sql/utility.rs` | [`features/workbench-db-advanced.md`](../features/workbench-db-advanced.md) |
| `crates/kubiq-host/src/mcp/store/confirm.rs` | [`features/workbench-db.md`](../features/workbench-db.md) |
| `crates/kubiq-host/src/mcp/store/mod.rs` | [`features/workbench-db.md`](../features/workbench-db.md) |
| `crates/kubiq-host/src/mcp/store/space.rs` | [`features/workbench-spaces.md`](../features/workbench-spaces.md) |
| `crates/kubiq-host/src/mcp/tasks.rs` | [`features/workbench-tasks.md`](../features/workbench-tasks.md), [`architecture.md`](./architecture.md), [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq-host/src/mcp/testing.rs` | [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq-host/src/mcp/tools.rs` | [`inbox/completed/drone.md`](../inbox/completed/drone.md) |
| `crates/kubiq-host/src/mcp/workspaces.rs` | [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq-host/src/mission/mod.rs` | [`features/workbench-tasks.md`](../features/workbench-tasks.md), [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq-host/src/mission/prompts.rs` | [`features/workbench-tasks.md`](../features/workbench-tasks.md) |
| `crates/kubiq-host/src/mission/runner.rs` | [`features/workbench-tasks.md`](../features/workbench-tasks.md), [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq-host/src/nav/lookup.rs` | [`indexing.md`](./indexing.md) |
| `crates/kubiq-host/src/nav/mod.rs` | [`indexing.md`](./indexing.md), [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq-host/src/nav/references.rs` | [`indexing.md`](./indexing.md) |
| `crates/kubiq-host/src/notebook/kernel.rs` | [`features/workbench-cells.md`](../features/workbench-cells.md) |
| `crates/kubiq-host/src/notebook/mod.rs` | [`features/workbench-cells.md`](../features/workbench-cells.md) |
| `crates/kubiq-host/src/notebook/news.rs` | [`features/workbench-cells.md`](../features/workbench-cells.md) |
| `crates/kubiq-host/src/notebook/server.rs` | [`features/workbench-cells.md`](../features/workbench-cells.md) |
| `crates/kubiq-host/src/notifications/mod.rs` | [`features/notifications.md`](../features/notifications.md), [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq-host/src/notifications/os.rs` | [`features/notifications.md`](../features/notifications.md) |
| `crates/kubiq-host/src/plan/blocks.rs` | [`features/workbench-tasks.md`](../features/workbench-tasks.md) |
| `crates/kubiq-host/src/plan/mod.rs` | [`features/workbench-tasks.md`](../features/workbench-tasks.md), [`architecture.md`](./architecture.md), [`transport-contract.md`](./transport-contract.md), [`wip/planning-system.md`](../wip/planning-system.md) |
| `crates/kubiq-host/src/plan/queue.rs` | [`features/workbench-cells.md`](../features/workbench-cells.md), [`features/workbench-tasks.md`](../features/workbench-tasks.md) |
| `crates/kubiq-host/src/plan/service.rs` | [`features/workbench-tasks.md`](../features/workbench-tasks.md), [`wip/planning-system.md`](../wip/planning-system.md) |
| `crates/kubiq-host/src/policy.rs` | [`agent-manager.md`](./agent-manager.md) |
| `crates/kubiq-host/src/projects.rs` | [`features/stats.md`](../features/stats.md), [`features/workbench.md`](../features/workbench.md), [`inbox/completed/clone-a-project.md`](../inbox/completed/clone-a-project.md), [`inbox/completed/web-panel-phase3.md`](../inbox/completed/web-panel-phase3.md), [`architecture.md`](./architecture.md) |
| `crates/kubiq-host/src/pty/mod.rs` | [`features/panes-and-terminals.md`](../features/panes-and-terminals.md) |
| `crates/kubiq-host/src/pty/stop.rs` | [`features/panes-and-terminals.md`](../features/panes-and-terminals.md) |
| `crates/kubiq-host/src/publish.rs` | [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq-host/src/quota.rs` | [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq-host/src/remote.rs` | [`features/drone.md`](../features/drone.md), [`architecture.md`](./architecture.md), [`operations.md`](./operations.md) |
| `crates/kubiq-host/src/repos/clone.rs` | [`features/workbench.md`](../features/workbench.md), [`inbox/completed/clone-a-project.md`](../inbox/completed/clone-a-project.md), [`version-control.md`](./version-control.md) |
| `crates/kubiq-host/src/repos/lend.rs` | [`features/connectors.md`](../features/connectors.md), [`features/workbench-git.md`](../features/workbench-git.md) |
| `crates/kubiq-host/src/repos/list.rs` | [`features/workbench.md`](../features/workbench.md), [`inbox/completed/clone-a-project.md`](../inbox/completed/clone-a-project.md), [`version-control.md`](./version-control.md) |
| `crates/kubiq-host/src/repos/mod.rs` | [`features/workbench.md`](../features/workbench.md), [`inbox/completed/clone-a-project.md`](../inbox/completed/clone-a-project.md), [`architecture.md`](./architecture.md), [`version-control.md`](./version-control.md) |
| `crates/kubiq-host/src/runbook.rs` | [`features/workbench-runbooks.md`](../features/workbench-runbooks.md) |
| `crates/kubiq-host/src/runners/mod.rs` | [`features/panes-and-terminals.md`](../features/panes-and-terminals.md) |
| `crates/kubiq-host/src/search/hits.rs` | [`indexing.md`](./indexing.md) |
| `crates/kubiq-host/src/search/walk.rs` | [`indexing.md`](./indexing.md) |
| `crates/kubiq-host/src/search/worker.rs` | [`indexing.md`](./indexing.md) |
| `crates/kubiq-host/src/settings.rs` | [`features/connectors.md`](../features/connectors.md), [`features/drone.md`](../features/drone.md), [`architecture.md`](./architecture.md) |
| `crates/kubiq-host/src/share/mod.rs` | [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq-host/src/share/pack.rs` | [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq-host/src/share/send.rs` | [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq-host/src/shelf.rs` | [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq-host/src/shell_integration.rs` | [`features/workbench.md`](../features/workbench.md) |
| `crates/kubiq-host/src/shells.rs` | [`features/panes-and-terminals.md`](../features/panes-and-terminals.md), [`inbox/completed/agent-vocabulary.md`](../inbox/completed/agent-vocabulary.md) |
| `crates/kubiq-host/src/spaces/agent_runs.rs` | [`features/workbench-spaces.md`](../features/workbench-spaces.md) |
| `crates/kubiq-host/src/spaces/bench.rs` | [`features/workbench-spaces.md`](../features/workbench-spaces.md) |
| `crates/kubiq-host/src/spaces/connections.rs` | [`features/workbench-spaces.md`](../features/workbench-spaces.md) |
| `crates/kubiq-host/src/spaces/instances.rs` | [`features/workbench-spaces.md`](../features/workbench-spaces.md) |
| `crates/kubiq-host/src/spaces/listen.rs` | [`features/workbench-spaces.md`](../features/workbench-spaces.md) |
| `crates/kubiq-host/src/spaces/mod.rs` | [`features/workbench-spaces.md`](../features/workbench-spaces.md) |
| `crates/kubiq-host/src/spaces/secrets.rs` | [`features/workbench-spaces.md`](../features/workbench-spaces.md) |
| `crates/kubiq-host/src/spaces/talk.rs` | [`features/workbench-spaces.md`](../features/workbench-spaces.md) |
| `crates/kubiq-host/src/spaces/tools.rs` | [`features/workbench-spaces.md`](../features/workbench-spaces.md) |
| `crates/kubiq-host/src/spaces/trace.rs` | [`features/workbench-spaces.md`](../features/workbench-spaces.md) |
| `crates/kubiq-host/src/store/file.rs` | [`features/drone.md`](../features/drone.md), [`features/workbench-tasks.md`](../features/workbench-tasks.md), [`architecture.md`](./architecture.md) |
| `crates/kubiq-host/src/store/harness.rs` | [`inbox/completed/agent-vocabulary.md`](../inbox/completed/agent-vocabulary.md) |
| `crates/kubiq-host/src/store/memory.rs` | [`architecture.md`](./architecture.md) |
| `crates/kubiq-host/src/store/mod.rs` | [`architecture.md`](./architecture.md) |
| `crates/kubiq-host/src/store/plan.rs` | [`features/workbench-tasks.md`](../features/workbench-tasks.md), [`architecture.md`](./architecture.md), [`transport-contract.md`](./transport-contract.md), [`wip/planning-system.md`](../wip/planning-system.md) |
| `crates/kubiq-host/src/store/project_dir.rs` | [`inbox/completed/db-explorer.md`](../inbox/completed/db-explorer.md), [`project-structure.md`](./project-structure.md) |
| `crates/kubiq-host/src/store/usage.rs` | [`features/stats.md`](../features/stats.md), [`project-structure.md`](./project-structure.md) |
| `crates/kubiq-host/src/tasksrc/forge.rs` | [`features/workbench-git.md`](../features/workbench-git.md), [`features/workbench-tasks.md`](../features/workbench-tasks.md) |
| `crates/kubiq-host/src/tasksrc/github/api.rs` | [`features/workbench-tasks.md`](../features/workbench-tasks.md) |
| `crates/kubiq-host/src/tasksrc/github/forge.rs` | [`features/workbench-git.md`](../features/workbench-git.md) |
| `crates/kubiq-host/src/tasksrc/github/mod.rs` | [`features/workbench-tasks.md`](../features/workbench-tasks.md) |
| `crates/kubiq-host/src/tasksrc/line.rs` | [`features/workbench-tasks.md`](../features/workbench-tasks.md) |
| `crates/kubiq-host/src/tasksrc/mod.rs` | [`features/workbench-tasks.md`](../features/workbench-tasks.md), [`inbox/partial/task-sources-proposal.md`](../inbox/partial/task-sources-proposal.md) |
| `crates/kubiq-host/src/tasksrc/outbound.rs` | [`features/workbench-tasks.md`](../features/workbench-tasks.md), [`inbox/partial/task-sources-proposal.md`](../inbox/partial/task-sources-proposal.md) |
| `crates/kubiq-host/src/tasksrc/projects/agents.rs` | [`features/workbench-tasks.md`](../features/workbench-tasks.md) |
| `crates/kubiq-host/src/tasksrc/projects/asks.rs` | [`features/workbench-tasks.md`](../features/workbench-tasks.md) |
| `crates/kubiq-host/src/tasksrc/projects/copies.rs` | [`features/workbench-tasks.md`](../features/workbench-tasks.md) |
| `crates/kubiq-host/src/tasksrc/projects/drafts.rs` | [`features/workbench-git.md`](../features/workbench-git.md) |
| `crates/kubiq-host/src/tasksrc/projects/local.rs` | [`features/workbench-git.md`](../features/workbench-git.md), [`features/workbench-tasks.md`](../features/workbench-tasks.md) |
| `crates/kubiq-host/src/tasksrc/projects/memory.rs` | [`features/workbench-tasks.md`](../features/workbench-tasks.md) |
| `crates/kubiq-host/src/tasksrc/projects/mod.rs` | [`features/workbench-tasks.md`](../features/workbench-tasks.md), [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq-host/src/tasksrc/projects/pulls.rs` | [`features/workbench-git.md`](../features/workbench-git.md) |
| `crates/kubiq-host/src/tasksrc/projects/steps.rs` | [`features/workbench-tasks.md`](../features/workbench-tasks.md) |
| `crates/kubiq-host/src/tasksrc/projects/verbs.rs` | [`features/workbench-tasks.md`](../features/workbench-tasks.md) |
| `crates/kubiq-host/src/tasksrc/projects/view.rs` | [`features/workbench-tasks.md`](../features/workbench-tasks.md) |
| `crates/kubiq-host/src/tasksrc/rights.rs` | [`features/workbench-tasks.md`](../features/workbench-tasks.md), [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq-host/src/tasksrc/service.rs` | [`features/workbench-tasks.md`](../features/workbench-tasks.md), [`inbox/partial/task-sources-proposal.md`](../inbox/partial/task-sources-proposal.md) |
| `crates/kubiq-host/src/tasksrc/store.rs` | [`features/workbench-tasks.md`](../features/workbench-tasks.md), [`inbox/partial/task-sources-proposal.md`](../inbox/partial/task-sources-proposal.md) |
| `crates/kubiq-host/src/tasksrc/sync.rs` | [`features/workbench-tasks.md`](../features/workbench-tasks.md), [`inbox/partial/task-sources-proposal.md`](../inbox/partial/task-sources-proposal.md) |
| `crates/kubiq-host/src/tasksrc/trello.rs` | [`features/workbench-tasks.md`](../features/workbench-tasks.md), [`inbox/partial/task-sources-proposal.md`](../inbox/partial/task-sources-proposal.md) |
| `crates/kubiq-host/src/tasksrc/wire.rs` | [`features/workbench-tasks.md`](../features/workbench-tasks.md) |
| `crates/kubiq-host/src/tests/mod.rs` | [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq-host/src/trust.rs` | [`project-structure.md`](./project-structure.md) |
| `crates/kubiq-host/src/updates/apply.rs` | [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq-host/src/updates/feed.rs` | [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq-host/src/updates/mod.rs` | [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq-host/src/watch/mod.rs` | [`architecture.md`](./architecture.md), [`indexing.md`](./indexing.md), [`version-control.md`](./version-control.md) |
| `crates/kubiq-host/src/web_assets/archive.rs` | [`inbox/completed/web-panel-phase3.md`](../inbox/completed/web-panel-phase3.md) |
| `crates/kubiq-host/src/web_assets/manifest.rs` | [`inbox/completed/web-panel-phase3.md`](../inbox/completed/web-panel-phase3.md) |
| `crates/kubiq-host/src/web_assets/mod.rs` | [`inbox/completed/web-panel-phase3.md`](../inbox/completed/web-panel-phase3.md), [`architecture.md`](./architecture.md), [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq-host/src/work/mod.rs` | [`features/workbench-tasks.md`](../features/workbench-tasks.md), [`architecture.md`](./architecture.md), [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq-host/tests/coordinator.rs` | [`features/panes-and-terminals.md`](../features/panes-and-terminals.md) |
| `crates/kubiq-host/tests/files.rs` | [`inbox/completed/web-panel-phase6.md`](../inbox/completed/web-panel-phase6.md) |
| `crates/kubiq-host/tests/usage.rs` | [`features/stats.md`](../features/stats.md) |
| `crates/kubiq-http/src/client.rs` | [`features/workbench-api.md`](../features/workbench-api.md) |
| `crates/kubiq-http/src/edit.rs` | [`features/workbench-api.md`](../features/workbench-api.md) |
| `crates/kubiq-http/src/lib.rs` | [`features/workbench-api.md`](../features/workbench-api.md) |
| `crates/kubiq-http/src/resolve.rs` | [`features/workbench-api.md`](../features/workbench-api.md) |
| `crates/kubiq-notebook/src/chart.rs` | [`features/workbench-cells.md`](../features/workbench-cells.md) |
| `crates/kubiq-notebook/src/doc.rs` | [`features/workbench-cells.md`](../features/workbench-cells.md) |
| `crates/kubiq-notebook/src/env.rs` | [`features/workbench-cells.md`](../features/workbench-cells.md) |
| `crates/kubiq-notebook/src/lib.rs` | [`features/workbench-cells.md`](../features/workbench-cells.md) |
| `crates/kubiq-notebook/src/nbformat.rs` | [`features/workbench-cells.md`](../features/workbench-cells.md) |
| `crates/kubiq-notebook/src/server.rs` | [`features/workbench-cells.md`](../features/workbench-cells.md) |
| `crates/kubiq-notebook/src/table.rs` | [`features/workbench-cells.md`](../features/workbench-cells.md) |
| `crates/kubiq-notebook/src/widgets.rs` | [`features/workbench-cells.md`](../features/workbench-cells.md) |
| `crates/kubiq-notebook/src/wire.rs` | [`features/workbench-cells.md`](../features/workbench-cells.md) |
| `crates/kubiq-proto/Cargo.toml` | [`project-structure.md`](./project-structure.md) |
| `crates/kubiq-proto/src/api.rs` | [`features/workbench-api.md`](../features/workbench-api.md), [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq-proto/src/ask.rs` | [`features/chat.md`](../features/chat.md), [`agent-manager.md`](./agent-manager.md), [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq-proto/src/assist.rs` | [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq-proto/src/blocks.rs` | [`features/workbench-tasks.md`](../features/workbench-tasks.md) |
| `crates/kubiq-proto/src/browser.rs` | [`project-structure.md`](./project-structure.md), [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq-proto/src/bus.rs` | [`features/panes-and-terminals.md`](../features/panes-and-terminals.md), [`architecture.md`](./architecture.md), [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq-proto/src/canvas.rs` | [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq-proto/src/carrier.rs` | [`features/drone.md`](../features/drone.md), [`inbox/completed/drone.md`](../inbox/completed/drone.md), [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq-proto/src/catalog.rs` | [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq-proto/src/connectors.rs` | [`features/connectors.md`](../features/connectors.md), [`inbox/completed/clone-a-project.md`](../inbox/completed/clone-a-project.md), [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq-proto/src/conversation.rs` | [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq-proto/src/db.rs` | [`features/workbench-db.md`](../features/workbench-db.md), [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq-proto/src/drone/manifest.rs` | [`features/drone.md`](../features/drone.md) |
| `crates/kubiq-proto/src/drone/mod.rs` | [`features/drone.md`](../features/drone.md) |
| `crates/kubiq-proto/src/exec.rs` | [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq-proto/src/ext.rs` | [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq-proto/src/feedback.rs` | [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq-proto/src/figure.rs` | [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq-proto/src/files.rs` | [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq-proto/src/git.rs` | [`transport-contract.md`](./transport-contract.md), [`version-control.md`](./version-control.md) |
| `crates/kubiq-proto/src/ids.rs` | [`features/connectors.md`](../features/connectors.md), [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq-proto/src/kb.rs` | [`wip/kb.md`](../wip/kb.md) |
| `crates/kubiq-proto/src/lib.rs` | [`architecture.md`](./architecture.md) |
| `crates/kubiq-proto/src/log.rs` | [`features/logs.md`](../features/logs.md), [`inbox/completed/claude-auth-problem.md`](../inbox/completed/claude-auth-problem.md), [`architecture.md`](./architecture.md) |
| `crates/kubiq-proto/src/mcp.rs` | [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq-proto/src/messages.rs` | [`features/connectors.md`](../features/connectors.md), [`features/stats.md`](../features/stats.md), [`inbox/completed/db-explorer.md`](../inbox/completed/db-explorer.md), [`inbox/completed/drone.md`](../inbox/completed/drone.md), [`inbox/completed/web-panel-phase3.md`](../inbox/completed/web-panel-phase3.md), [`transport-contract.md`](./transport-contract.md), [`wip/kb.md`](../wip/kb.md) |
| `crates/kubiq-proto/src/mission.rs` | [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq-proto/src/nav.rs` | [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq-proto/src/notebook.rs` | [`features/workbench-cells.md`](../features/workbench-cells.md) |
| `crates/kubiq-proto/src/notifications.rs` | [`features/notifications.md`](../features/notifications.md), [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq-proto/src/plan.rs` | [`features/workbench-tasks.md`](../features/workbench-tasks.md), [`transport-contract.md`](./transport-contract.md), [`wip/planning-system.md`](../wip/planning-system.md) |
| `crates/kubiq-proto/src/policy.rs` | [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq-proto/src/projects.rs` | [`features/drone.md`](../features/drone.md), [`inbox/completed/clone-a-project.md`](../inbox/completed/clone-a-project.md), [`indexing.md`](./indexing.md), [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq-proto/src/providers.rs` | [`features/workbench-tasks.md`](../features/workbench-tasks.md), [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq-proto/src/publish.rs` | [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq-proto/src/quota.rs` | [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq-proto/src/remote_tools.rs` | [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq-proto/src/repos.rs` | [`features/workbench.md`](../features/workbench.md), [`inbox/completed/clone-a-project.md`](../inbox/completed/clone-a-project.md), [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq-proto/src/runbook.rs` | [`features/workbench-runbooks.md`](../features/workbench-runbooks.md) |
| `crates/kubiq-proto/src/settings.rs` | [`features/connectors.md`](../features/connectors.md), [`features/drone.md`](../features/drone.md), [`features/workbench-db-advanced.md`](../features/workbench-db-advanced.md), [`indexing.md`](./indexing.md), [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq-proto/src/share.rs` | [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq-proto/src/spaces.rs` | [`features/workbench-spaces.md`](../features/workbench-spaces.md), [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq-proto/src/ssh.rs` | [`features/drone.md`](../features/drone.md) |
| `crates/kubiq-proto/src/stats.rs` | [`features/stats.md`](../features/stats.md), [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq-proto/src/tasksrc.rs` | [`features/workbench-tasks.md`](../features/workbench-tasks.md), [`inbox/partial/task-sources-proposal.md`](../inbox/partial/task-sources-proposal.md), [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq-proto/src/tests.rs` | [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq-proto/src/tools.rs` | [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq-proto/src/tunnel.rs` | [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq-proto/src/update.rs` | [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq-proto/src/wire.rs` | [`architecture.md`](./architecture.md), [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq-proto/src/work.rs` | [`inbox/completed/agent-setup.md`](../inbox/completed/agent-setup.md), [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq-proto/src/workspace.rs` | [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq-runbook/src/edit.rs` | [`features/workbench-runbooks.md`](../features/workbench-runbooks.md) |
| `crates/kubiq-runbook/src/evidence.rs` | [`features/workbench-runbooks.md`](../features/workbench-runbooks.md) |
| `crates/kubiq-runbook/src/excerpt.rs` | [`features/workbench-runbooks.md`](../features/workbench-runbooks.md) |
| `crates/kubiq-runbook/src/graph.rs` | [`features/workbench-runbooks.md`](../features/workbench-runbooks.md) |
| `crates/kubiq-runbook/src/guide.md` | [`features/workbench-runbooks.md`](../features/workbench-runbooks.md) |
| `crates/kubiq-runbook/src/lib.rs` | [`features/workbench-runbooks.md`](../features/workbench-runbooks.md) |
| `crates/kubiq-runbook/src/project.rs` | [`features/workbench-runbooks.md`](../features/workbench-runbooks.md) |
| `crates/kubiq-runbook/src/service.rs` | [`features/workbench-runbooks.md`](../features/workbench-runbooks.md) |
| `crates/kubiq-runbook/src/shell.rs` | [`features/workbench-runbooks.md`](../features/workbench-runbooks.md) |
| `crates/kubiq-runbook/src/structure.rs` | [`features/workbench-runbooks.md`](../features/workbench-runbooks.md) |
| `crates/kubiq-runbook/src/view.rs` | [`features/workbench-runbooks.md`](../features/workbench-runbooks.md) |
| `crates/kubiq-spaces/src/agent_runs.rs` | [`features/workbench-spaces.md`](../features/workbench-spaces.md) |
| `crates/kubiq-spaces/src/assets.rs` | [`features/workbench-spaces.md`](../features/workbench-spaces.md) |
| `crates/kubiq-spaces/src/channel.rs` | [`features/workbench-spaces.md`](../features/workbench-spaces.md) |
| `crates/kubiq-spaces/src/check.rs` | [`features/workbench-spaces.md`](../features/workbench-spaces.md) |
| `crates/kubiq-spaces/src/connections.rs` | [`features/workbench-spaces.md`](../features/workbench-spaces.md) |
| `crates/kubiq-spaces/src/dialogs.rs` | [`features/workbench-spaces.md`](../features/workbench-spaces.md) |
| `crates/kubiq-spaces/src/editor.rs` | [`features/workbench-spaces.md`](../features/workbench-spaces.md) |
| `crates/kubiq-spaces/src/grants.rs` | [`features/workbench-spaces.md`](../features/workbench-spaces.md) |
| `crates/kubiq-spaces/src/host.rs` | [`features/workbench-spaces.md`](../features/workbench-spaces.md) |
| `crates/kubiq-spaces/src/instances.rs` | [`features/workbench-spaces.md`](../features/workbench-spaces.md) |
| `crates/kubiq-spaces/src/lib.rs` | [`features/workbench-spaces.md`](../features/workbench-spaces.md) |
| `crates/kubiq-spaces/src/links.rs` | [`features/workbench-spaces.md`](../features/workbench-spaces.md) |
| `crates/kubiq-spaces/src/manifest_edit.rs` | [`features/workbench-spaces.md`](../features/workbench-spaces.md) |
| `crates/kubiq-spaces/src/nsh.rs` | [`features/workbench-spaces.md`](../features/workbench-spaces.md) |
| `crates/kubiq-spaces/src/oidc.rs` | [`features/workbench-spaces.md`](../features/workbench-spaces.md) |
| `crates/kubiq-spaces/src/picks.rs` | [`features/workbench-spaces.md`](../features/workbench-spaces.md) |
| `crates/kubiq-spaces/src/proto.rs` | [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq-spaces/src/runtime/compile.rs` | [`features/workbench-spaces.md`](../features/workbench-spaces.md) |
| `crates/kubiq-spaces/src/runtime/lint.rs` | [`features/workbench-spaces.md`](../features/workbench-spaces.md) |
| `crates/kubiq-spaces/src/scopes.rs` | [`features/workbench-spaces.md`](../features/workbench-spaces.md) |
| `crates/kubiq-spaces/src/secrets.rs` | [`features/workbench-spaces.md`](../features/workbench-spaces.md) |
| `crates/kubiq-spaces/src/shell.rs` | [`features/workbench-spaces.md`](../features/workbench-spaces.md) |
| `crates/kubiq-spaces/src/testing.rs` | [`features/workbench-spaces.md`](../features/workbench-spaces.md) |
| `crates/kubiq-spaces/src/tools.rs` | [`features/workbench-spaces.md`](../features/workbench-spaces.md) |
| `crates/kubiq-spaces/src/work.rs` | [`features/workbench-spaces.md`](../features/workbench-spaces.md) |
| `crates/kubiq-spaces/src/workshop.rs` | [`features/workbench-spaces.md`](../features/workbench-spaces.md) |
| `crates/kubiq-tunnel/Cargo.toml` | [`project-structure.md`](./project-structure.md) |
| `crates/kubiq-tunnel/src/duplex.rs` | [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq-tunnel/src/mux.rs` | [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq-tunnel/src/pin.rs` | [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq-tunnel/src/proxy.rs` | [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq-tunnel/src/registry.rs` | [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq-tunnel/src/tls.rs` | [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq/Cargo.toml` | [`inbox/completed/web-panel-phase6.md`](../inbox/completed/web-panel-phase6.md), [`project-structure.md`](./project-structure.md) |
| `crates/kubiq/assets/web/bridge.js` | [`inbox/completed/web-panel-phase2.md`](../inbox/completed/web-panel-phase2.md) |
| `crates/kubiq/assets/web/drawio/app.js` | [`inbox/completed/web-panel-phase45.md`](../inbox/completed/web-panel-phase45.md) |
| `crates/kubiq/assets/web/drawio/index.html` | [`inbox/completed/web-panel-phase45.md`](../inbox/completed/web-panel-phase45.md) |
| `crates/kubiq/assets/web/excalidraw/app.js` | [`inbox/completed/web-panel-phase45.md`](../inbox/completed/web-panel-phase45.md) |
| `crates/kubiq/assets/web/excalidraw/index.html` | [`inbox/completed/web-panel-phase45.md`](../inbox/completed/web-panel-phase45.md) |
| `crates/kubiq/assets/web/plotly/app.js` | [`features/workbench-cells.md`](../features/workbench-cells.md) |
| `crates/kubiq/build.rs` | [`inbox/completed/web-panel-phase2.md`](../inbox/completed/web-panel-phase2.md) |
| `crates/kubiq/src/app/about.rs` | [`features/workbench.md`](../features/workbench.md) |
| `crates/kubiq/src/app/agent_setup.rs` | [`features/onboarding.md`](../features/onboarding.md) |
| `crates/kubiq/src/app/agents.rs` | [`features/chat.md`](../features/chat.md), [`features/workbench-agents.md`](../features/workbench-agents.md), [`inbox/completed/agent-vocabulary.md`](../inbox/completed/agent-vocabulary.md) |
| `crates/kubiq/src/app/api/mod.rs` | [`features/workbench-api.md`](../features/workbench-api.md) |
| `crates/kubiq/src/app/ask.rs` | [`features/chat.md`](../features/chat.md), [`features/notifications.md`](../features/notifications.md) |
| `crates/kubiq/src/app/board.rs` | [`features/workbench-tasks.md`](../features/workbench-tasks.md) |
| `crates/kubiq/src/app/boot.rs` | [`features/chat.md`](../features/chat.md), [`architecture.md`](./architecture.md) |
| `crates/kubiq/src/app/browser.rs` | [`features/workbench.md`](../features/workbench.md), [`project-structure.md`](./project-structure.md) |
| `crates/kubiq/src/app/browser/space.rs` | [`features/workbench-spaces.md`](../features/workbench-spaces.md) |
| `crates/kubiq/src/app/canvas.rs` | [`features/chat.md`](../features/chat.md) |
| `crates/kubiq/src/app/capture.rs` | [`features/workbench-ide.md`](../features/workbench-ide.md) |
| `crates/kubiq/src/app/catalog.rs` | [`features/workbench.md`](../features/workbench.md) |
| `crates/kubiq/src/app/chat.rs` | [`features/chat.md`](../features/chat.md) |
| `crates/kubiq/src/app/clipboard.rs` | [`features/chat.md`](../features/chat.md), [`features/panes-and-terminals.md`](../features/panes-and-terminals.md), [`features/workbench-ide.md`](../features/workbench-ide.md) |
| `crates/kubiq/src/app/clone.rs` | [`features/workbench.md`](../features/workbench.md), [`inbox/completed/clone-a-project.md`](../inbox/completed/clone-a-project.md) |
| `crates/kubiq/src/app/connect.rs` | [`features/connectors.md`](../features/connectors.md) |
| `crates/kubiq/src/app/db/admin.rs` | [`features/workbench-db-advanced.md`](../features/workbench-db-advanced.md) |
| `crates/kubiq/src/app/db/copy.rs` | [`features/workbench-db-advanced.md`](../features/workbench-db-advanced.md) |
| `crates/kubiq/src/app/db/docs.rs` | [`features/workbench-db.md`](../features/workbench-db.md) |
| `crates/kubiq/src/app/db/explorer.rs` | [`features/workbench-db.md`](../features/workbench-db.md) |
| `crates/kubiq/src/app/db/item.rs` | [`features/workbench-db-advanced.md`](../features/workbench-db-advanced.md) |
| `crates/kubiq/src/app/db/maintenance.rs` | [`features/workbench-db-advanced.md`](../features/workbench-db-advanced.md) |
| `crates/kubiq/src/app/db/mod.rs` | [`features/workbench-db.md`](../features/workbench-db.md) |
| `crates/kubiq/src/app/db/ms_props.rs` | [`features/workbench-db-advanced.md`](../features/workbench-db-advanced.md) |
| `crates/kubiq/src/app/db/ms_roles.rs` | [`features/workbench-db-advanced.md`](../features/workbench-db-advanced.md) |
| `crates/kubiq/src/app/db/object.rs` | [`features/workbench-db-advanced.md`](../features/workbench-db-advanced.md) |
| `crates/kubiq/src/app/db/queries.rs` | [`features/workbench-db.md`](../features/workbench-db.md) |
| `crates/kubiq/src/app/db/roles.rs` | [`features/workbench-db-advanced.md`](../features/workbench-db-advanced.md) |
| `crates/kubiq/src/app/db/settings.rs` | [`features/workbench-db.md`](../features/workbench-db.md) |
| `crates/kubiq/src/app/db/sql.rs` | [`features/workbench-db.md`](../features/workbench-db.md) |
| `crates/kubiq/src/app/db/table.rs` | [`features/workbench-db.md`](../features/workbench-db.md) |
| `crates/kubiq/src/app/db/table_props.rs` | [`features/workbench-db-advanced.md`](../features/workbench-db-advanced.md) |
| `crates/kubiq/src/app/db/utility.rs` | [`features/workbench-db-advanced.md`](../features/workbench-db-advanced.md) |
| `crates/kubiq/src/app/devtools.rs` | [`features/workbench.md`](../features/workbench.md) |
| `crates/kubiq/src/app/editor.rs` | [`features/panes-and-terminals.md`](../features/panes-and-terminals.md), [`features/workbench-tasks.md`](../features/workbench-tasks.md), [`inbox/completed/web-panel-phase6.md`](../inbox/completed/web-panel-phase6.md) |
| `crates/kubiq/src/app/explorer.rs` | [`features/workbench-ide.md`](../features/workbench-ide.md), [`inbox/completed/web-panel-phase6.md`](../inbox/completed/web-panel-phase6.md) |
| `crates/kubiq/src/app/extension.rs` | [`features/workbench.md`](../features/workbench.md) |
| `crates/kubiq/src/app/feedback.rs` | [`features/workbench-ide.md`](../features/workbench-ide.md) |
| `crates/kubiq/src/app/figures.rs` | [`features/chat.md`](../features/chat.md) |
| `crates/kubiq/src/app/git.rs` | [`features/workbench-git.md`](../features/workbench-git.md), [`version-control.md`](./version-control.md) |
| `crates/kubiq/src/app/help.rs` | [`wip/help.md`](../wip/help.md) |
| `crates/kubiq/src/app/help_images.rs` | [`wip/help.md`](../wip/help.md) |
| `crates/kubiq/src/app/host_browse.rs` | [`features/drone.md`](../features/drone.md), [`features/workbench.md`](../features/workbench.md), [`components.md`](./components.md) |
| `crates/kubiq/src/app/hosts.rs` | [`features/drone.md`](../features/drone.md), [`features/workbench.md`](../features/workbench.md), [`architecture.md`](./architecture.md) |
| `crates/kubiq/src/app/image_edit.rs` | [`features/workbench-ide.md`](../features/workbench-ide.md) |
| `crates/kubiq/src/app/items.rs` | [`features/workbench-tasks.md`](../features/workbench-tasks.md) |
| `crates/kubiq/src/app/items_verbs.rs` | [`features/workbench-tasks.md`](../features/workbench-tasks.md) |
| `crates/kubiq/src/app/kb.rs` | [`wip/kb.md`](../wip/kb.md) |
| `crates/kubiq/src/app/kubiq_agent.rs` | [`features/stats.md`](../features/stats.md) |
| `crates/kubiq/src/app/mark.rs` | [`features/workbench-ide.md`](../features/workbench-ide.md) |
| `crates/kubiq/src/app/mission.rs` | [`features/workbench-agents.md`](../features/workbench-agents.md), [`features/workbench-tasks.md`](../features/workbench-tasks.md) |
| `crates/kubiq/src/app/mod.rs` | [`features/panes-and-terminals.md`](../features/panes-and-terminals.md), [`features/workbench.md`](../features/workbench.md), [`inbox/completed/teams-cross-project.md`](../inbox/completed/teams-cross-project.md), [`architecture.md`](./architecture.md), [`ui-and-design.md`](./ui-and-design.md) |
| `crates/kubiq/src/app/nav.rs` | [`features/workbench.md`](../features/workbench.md) |
| `crates/kubiq/src/app/new_agent.rs` | [`features/workbench-agents.md`](../features/workbench-agents.md) |
| `crates/kubiq/src/app/new_mission.rs` | [`features/workbench-tasks.md`](../features/workbench-tasks.md) |
| `crates/kubiq/src/app/notebook.rs` | [`features/workbench-cells.md`](../features/workbench-cells.md) |
| `crates/kubiq/src/app/notebook_outputs.rs` | [`features/workbench-cells.md`](../features/workbench-cells.md) |
| `crates/kubiq/src/app/notifications.rs` | [`features/notifications.md`](../features/notifications.md) |
| `crates/kubiq/src/app/onboarding.rs` | [`features/onboarding.md`](../features/onboarding.md), [`features/workbench.md`](../features/workbench.md) |
| `crates/kubiq/src/app/panels.rs` | [`features/chat.md`](../features/chat.md), [`features/panes-and-terminals.md`](../features/panes-and-terminals.md), [`features/workbench.md`](../features/workbench.md) |
| `crates/kubiq/src/app/picker.rs` | [`features/chat.md`](../features/chat.md), [`features/workbench.md`](../features/workbench.md), [`components.md`](./components.md) |
| `crates/kubiq/src/app/place.rs` | [`features/workbench.md`](../features/workbench.md) |
| `crates/kubiq/src/app/plan.rs` | [`features/workbench-tasks.md`](../features/workbench-tasks.md) |
| `crates/kubiq/src/app/policy.rs` | [`features/workbench.md`](../features/workbench.md) |
| `crates/kubiq/src/app/present.rs` | [`features/workbench.md`](../features/workbench.md) |
| `crates/kubiq/src/app/projects.rs` | [`features/chat.md`](../features/chat.md), [`features/drone.md`](../features/drone.md), [`features/workbench.md`](../features/workbench.md), [`inbox/completed/settings-ux.md`](../inbox/completed/settings-ux.md) |
| `crates/kubiq/src/app/providers.rs` | [`features/workbench-tasks.md`](../features/workbench-tasks.md) |
| `crates/kubiq/src/app/providers_page.rs` | [`features/workbench-tasks.md`](../features/workbench-tasks.md) |
| `crates/kubiq/src/app/publish.rs` | [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq/src/app/pulls.rs` | [`features/workbench-tasks.md`](../features/workbench-tasks.md) |
| `crates/kubiq/src/app/quick_open.rs` | [`features/workbench.md`](../features/workbench.md) |
| `crates/kubiq/src/app/remote_connect.rs` | [`features/drone.md`](../features/drone.md), [`features/workbench.md`](../features/workbench.md), [`architecture.md`](./architecture.md), [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq/src/app/runbook.rs` | [`features/workbench-runbooks.md`](../features/workbench-runbooks.md) |
| `crates/kubiq/src/app/settings.rs` | [`features/connectors.md`](../features/connectors.md), [`features/panes-and-terminals.md`](../features/panes-and-terminals.md), [`features/workbench.md`](../features/workbench.md) |
| `crates/kubiq/src/app/share.rs` | [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq/src/app/shell.rs` | [`features/chat.md`](../features/chat.md), [`features/stats.md`](../features/stats.md), [`features/workbench.md`](../features/workbench.md), [`inbox/completed/teams-cross-project.md`](../inbox/completed/teams-cross-project.md), [`inbox/completed/web-panel-phase6.md`](../inbox/completed/web-panel-phase6.md), [`ui-and-design.md`](./ui-and-design.md) |
| `crates/kubiq/src/app/sink.rs` | [`features/workbench-sink.md`](../features/workbench-sink.md) |
| `crates/kubiq/src/app/size.rs` | [`features/workbench.md`](../features/workbench.md), [`ui-and-design.md`](./ui-and-design.md) |
| `crates/kubiq/src/app/space_picture.rs` | [`features/workbench-spaces.md`](../features/workbench-spaces.md) |
| `crates/kubiq/src/app/spaces.rs` | [`features/workbench-spaces.md`](../features/workbench-spaces.md) |
| `crates/kubiq/src/app/ssh_connect.rs` | [`features/drone.md`](../features/drone.md), [`features/workbench.md`](../features/workbench.md), [`architecture.md`](./architecture.md) |
| `crates/kubiq/src/app/stats.rs` | [`features/stats.md`](../features/stats.md) |
| `crates/kubiq/src/app/store.rs` | [`features/workbench.md`](../features/workbench.md) |
| `crates/kubiq/src/app/tasksrc.rs` | [`features/workbench-tasks.md`](../features/workbench-tasks.md), [`inbox/partial/task-sources-proposal.md`](../inbox/partial/task-sources-proposal.md) |
| `crates/kubiq/src/app/teams.rs` | [`features/workbench-teams.md`](../features/workbench-teams.md), [`inbox/completed/teams-cross-project.md`](../inbox/completed/teams-cross-project.md), [`components.md`](./components.md) |
| `crates/kubiq/src/app/teams_span.rs` | [`features/workbench-teams.md`](../features/workbench-teams.md) |
| `crates/kubiq/src/app/tour.rs` | [`features/workbench-ide.md`](../features/workbench-ide.md), [`operations.md`](./operations.md) |
| `crates/kubiq/src/app/tunnels.rs` | [`features/drone.md`](../features/drone.md), [`transport-contract.md`](./transport-contract.md) |
| `crates/kubiq/src/app/unix_connect.rs` | [`features/drone.md`](../features/drone.md), [`features/workbench.md`](../features/workbench.md) |
| `crates/kubiq/src/app/updates.rs` | [`features/workbench.md`](../features/workbench.md) |
| `crates/kubiq/src/app/vim.rs` | [`features/workbench.md`](../features/workbench.md) |
| `crates/kubiq/src/app/web_panel.rs` | [`features/workbench-ide.md`](../features/workbench-ide.md), [`inbox/completed/web-panel-phase45.md`](../inbox/completed/web-panel-phase45.md), [`inbox/completed/web-panel-phase6.md`](../inbox/completed/web-panel-phase6.md), [`wip/kb.md`](../wip/kb.md) |
| `crates/kubiq/src/app/wire.rs` | [`features/chat.md`](../features/chat.md), [`features/notifications.md`](../features/notifications.md), [`features/panes-and-terminals.md`](../features/panes-and-terminals.md), [`features/stats.md`](../features/stats.md), [`features/workbench-tasks.md`](../features/workbench-tasks.md), [`architecture.md`](./architecture.md), [`ui-and-design.md`](./ui-and-design.md) |
| `crates/kubiq/src/app/workspace.rs` | [`features/workbench.md`](../features/workbench.md) |
| `crates/kubiq/src/devtools/codec.rs` | [`features/workbench.md`](../features/workbench.md) |
| `crates/kubiq/src/devtools/detect.rs` | [`features/workbench.md`](../features/workbench.md) |
| `crates/kubiq/src/devtools/diff.rs` | [`features/workbench.md`](../features/workbench.md) |
| `crates/kubiq/src/devtools/hash.rs` | [`features/workbench.md`](../features/workbench.md) |
| `crates/kubiq/src/devtools/jwt.rs` | [`features/workbench.md`](../features/workbench.md) |
| `crates/kubiq/src/devtools/lorem.rs` | [`features/workbench.md`](../features/workbench.md) |
| `crates/kubiq/src/devtools/mod.rs` | [`features/workbench.md`](../features/workbench.md) |
| `crates/kubiq/src/devtools/time.rs` | [`features/workbench.md`](../features/workbench.md) |
| `crates/kubiq/src/devtools/uuids.rs` | [`features/workbench.md`](../features/workbench.md) |
| `crates/kubiq/src/ext/connector.rs` | [`features/connectors.md`](../features/connectors.md) |
| `crates/kubiq/src/ext/db_admin.rs` | [`features/workbench-db-advanced.md`](../features/workbench-db-advanced.md) |
| `crates/kubiq/src/ext/facet.rs` | [`features/workbench-ide.md`](../features/workbench-ide.md), [`architecture.md`](./architecture.md) |
| `crates/kubiq/src/ext/id.rs` | [`architecture.md`](./architecture.md) |
| `crates/kubiq/src/ext/ids.rs` | [`architecture.md`](./architecture.md) |
| `crates/kubiq/src/ext/menu.rs` | [`features/workbench.md`](../features/workbench.md), [`architecture.md`](./architecture.md) |
| `crates/kubiq/src/ext/mod.rs` | [`architecture.md`](./architecture.md) |
| `crates/kubiq/src/ext/origin.rs` | [`features/drone.md`](../features/drone.md) |
| `crates/kubiq/src/ext/panel.rs` | [`features/workbench.md`](../features/workbench.md) |
| `crates/kubiq/src/ext/rail.rs` | [`features/workbench.md`](../features/workbench.md), [`architecture.md`](./architecture.md) |
| `crates/kubiq/src/ext/registry.rs` | [`architecture.md`](./architecture.md) |
| `crates/kubiq/src/ext/runner.rs` | [`architecture.md`](./architecture.md) |
| `crates/kubiq/src/ext/settings.rs` | [`features/workbench.md`](../features/workbench.md), [`architecture.md`](./architecture.md) |
| `crates/kubiq/src/ext/viewer.rs` | [`features/workbench-ide.md`](../features/workbench-ide.md), [`architecture.md`](./architecture.md) |
| `crates/kubiq/src/lib.rs` | [`architecture.md`](./architecture.md) |
| `crates/kubiq/src/state/a2ui.rs` | [`features/workbench-sink.md`](../features/workbench-sink.md) |
| `crates/kubiq/src/state/a2ui/action.rs` | [`features/workbench-sink.md`](../features/workbench-sink.md) |
| `crates/kubiq/src/state/a2ui/chart.rs` | [`features/workbench-sink.md`](../features/workbench-sink.md) |
| `crates/kubiq/src/state/a2ui/data.rs` | [`features/workbench-sink.md`](../features/workbench-sink.md) |
| `crates/kubiq/src/state/a2ui/eval.rs` | [`features/workbench-sink.md`](../features/workbench-sink.md) |
| `crates/kubiq/src/state/a2ui/kubiq-catalog.json` | [`features/workbench-sink.md`](../features/workbench-sink.md) |
| `crates/kubiq/src/state/a2ui/live.rs` | [`features/workbench-sink.md`](../features/workbench-sink.md) |
| `crates/kubiq/src/state/a2ui/path.rs` | [`features/workbench-sink.md`](../features/workbench-sink.md) |
| `crates/kubiq/src/state/a2ui/svg.rs` | [`features/workbench-sink.md`](../features/workbench-sink.md) |
| `crates/kubiq/src/state/a2ui/transient.rs` | [`features/workbench-sink.md`](../features/workbench-sink.md) |
| `crates/kubiq/src/state/a2ui/value.rs` | [`features/workbench-sink.md`](../features/workbench-sink.md) |
| `crates/kubiq/src/state/about.rs` | [`features/workbench.md`](../features/workbench.md) |
| `crates/kubiq/src/state/agent_setup.rs` | [`features/onboarding.md`](../features/onboarding.md) |
| `crates/kubiq/src/state/agents.rs` | [`features/workbench-agents.md`](../features/workbench-agents.md), [`components.md`](./components.md) |
| `crates/kubiq/src/state/api/mod.rs` | [`features/workbench-api.md`](../features/workbench-api.md) |
| `crates/kubiq/src/state/ask.rs` | [`features/chat.md`](../features/chat.md), [`inbox/partial/hitl-registered-dialogs.md`](../inbox/partial/hitl-registered-dialogs.md) |
| `crates/kubiq/src/state/board.rs` | [`features/workbench-tasks.md`](../features/workbench-tasks.md), [`ui-and-design.md`](./ui-and-design.md) |
| `crates/kubiq/src/state/browser.rs` | [`features/workbench.md`](../features/workbench.md) |
| `crates/kubiq/src/state/canvas.rs` | [`features/chat.md`](../features/chat.md) |
| `crates/kubiq/src/state/catalog.rs` | [`features/workbench.md`](../features/workbench.md) |
| `crates/kubiq/src/state/chat.rs` | [`features/chat.md`](../features/chat.md) |
| `crates/kubiq/src/state/clone.rs` | [`features/workbench.md`](../features/workbench.md), [`inbox/completed/clone-a-project.md`](../inbox/completed/clone-a-project.md) |
| `crates/kubiq/src/state/connect.rs` | [`features/connectors.md`](../features/connectors.md) |
| `crates/kubiq/src/state/conversation.rs` | [`features/chat.md`](../features/chat.md), [`features/workbench-agents.md`](../features/workbench-agents.md), [`inbox/completed/agent-setup.md`](../inbox/completed/agent-setup.md), [`inbox/completed/subagent-status-dictionaries-and-hexagon.md`](../inbox/completed/subagent-status-dictionaries-and-hexagon.md), [`components.md`](./components.md) |
| `crates/kubiq/src/state/db/admin.rs` | [`features/workbench-db-advanced.md`](../features/workbench-db-advanced.md) |
| `crates/kubiq/src/state/db/changes.rs` | [`features/workbench-db-advanced.md`](../features/workbench-db-advanced.md) |
| `crates/kubiq/src/state/db/copy.rs` | [`features/workbench-db-advanced.md`](../features/workbench-db-advanced.md) |
| `crates/kubiq/src/state/db/docs.rs` | [`features/workbench-db.md`](../features/workbench-db.md) |
| `crates/kubiq/src/state/db/form.rs` | [`features/workbench-db.md`](../features/workbench-db.md) |
| `crates/kubiq/src/state/db/item.rs` | [`features/workbench-db-advanced.md`](../features/workbench-db-advanced.md) |
| `crates/kubiq/src/state/db/jobs.rs` | [`features/workbench-db-advanced.md`](../features/workbench-db-advanced.md) |
| `crates/kubiq/src/state/db/maintenance.rs` | [`features/workbench-db-advanced.md`](../features/workbench-db-advanced.md) |
| `crates/kubiq/src/state/db/mod.rs` | [`features/workbench-db.md`](../features/workbench-db.md) |
| `crates/kubiq/src/state/db/ms_changes.rs` | [`features/workbench-db-advanced.md`](../features/workbench-db-advanced.md) |
| `crates/kubiq/src/state/db/ms_principals.rs` | [`features/workbench-db-advanced.md`](../features/workbench-db-advanced.md) |
| `crates/kubiq/src/state/db/object.rs` | [`features/workbench-db-advanced.md`](../features/workbench-db-advanced.md) |
| `crates/kubiq/src/state/db/open_file.rs` | [`features/workbench-db.md`](../features/workbench-db.md) |
| `crates/kubiq/src/state/db/pending.rs` | [`features/workbench-db.md`](../features/workbench-db.md) |
| `crates/kubiq/src/state/db/queries.rs` | [`features/workbench-db.md`](../features/workbench-db.md) |
| `crates/kubiq/src/state/db/roles.rs` | [`features/workbench-db-advanced.md`](../features/workbench-db-advanced.md) |
| `crates/kubiq/src/state/db/sql.rs` | [`features/workbench-db.md`](../features/workbench-db.md) |
| `crates/kubiq/src/state/db/table.rs` | [`features/workbench-db.md`](../features/workbench-db.md) |
| `crates/kubiq/src/state/db/tree.rs` | [`features/workbench-db.md`](../features/workbench-db.md) |
| `crates/kubiq/src/state/db/utility.rs` | [`features/workbench-db-advanced.md`](../features/workbench-db-advanced.md) |
| `crates/kubiq/src/state/devtools.rs` | [`features/workbench.md`](../features/workbench.md) |
| `crates/kubiq/src/state/diagrams.rs` | [`features/workbench-ide.md`](../features/workbench-ide.md), [`inbox/completed/web-panel-phase6.md`](../inbox/completed/web-panel-phase6.md) |
| `crates/kubiq/src/state/diagrams/check.rs` | [`features/workbench-ide.md`](../features/workbench-ide.md) |
| `crates/kubiq/src/state/diagrams/colours.rs` | [`features/workbench-ide.md`](../features/workbench-ide.md) |
| `crates/kubiq/src/state/diagrams/style.rs` | [`features/workbench-ide.md`](../features/workbench-ide.md) |
| `crates/kubiq/src/state/diagrams/text.rs` | [`features/workbench-ide.md`](../features/workbench-ide.md) |
| `crates/kubiq/src/state/dock.rs` | [`features/chat.md`](../features/chat.md), [`features/logs.md`](../features/logs.md), [`features/panes-and-terminals.md`](../features/panes-and-terminals.md), [`features/workbench.md`](../features/workbench.md), [`inbox/completed/agent-vocabulary.md`](../inbox/completed/agent-vocabulary.md), [`inbox/completed/db-explorer.md`](../inbox/completed/db-explorer.md), [`wip/kb.md`](../wip/kb.md) |
| `crates/kubiq/src/state/document.rs` | [`features/workbench-tasks.md`](../features/workbench-tasks.md), [`wip/planning-system.md`](../wip/planning-system.md) |
| `crates/kubiq/src/state/editor.rs` | [`features/workbench-ide.md`](../features/workbench-ide.md), [`inbox/completed/web-panel-phase6.md`](../inbox/completed/web-panel-phase6.md), [`components.md`](./components.md), [`wip/kb.md`](../wip/kb.md) |
| `crates/kubiq/src/state/explorer/menu.rs` | [`features/workbench-ide.md`](../features/workbench-ide.md), [`inbox/completed/web-panel-phase6.md`](../inbox/completed/web-panel-phase6.md) |
| `crates/kubiq/src/state/explorer/mod.rs` | [`features/workbench-ide.md`](../features/workbench-ide.md), [`inbox/completed/web-panel-phase6.md`](../inbox/completed/web-panel-phase6.md) |
| `crates/kubiq/src/state/explorer/rows.rs` | [`features/workbench-ide.md`](../features/workbench-ide.md) |
| `crates/kubiq/src/state/explorer/sections.rs` | [`features/workbench.md`](../features/workbench.md) |
| `crates/kubiq/src/state/explorer/templates.rs` | [`features/workbench-cells.md`](../features/workbench-cells.md) |
| `crates/kubiq/src/state/explorer/tree.rs` | [`features/workbench-ide.md`](../features/workbench-ide.md) |
| `crates/kubiq/src/state/feedback.rs` | [`features/workbench-ide.md`](../features/workbench-ide.md) |
| `crates/kubiq/src/state/figures.rs` | [`features/chat.md`](../features/chat.md) |
| `crates/kubiq/src/state/file_picker.rs` | [`features/workbench.md`](../features/workbench.md), [`components.md`](./components.md), [`ui-and-design.md`](./ui-and-design.md) |
| `crates/kubiq/src/state/git.rs` | [`features/workbench-git.md`](../features/workbench-git.md), [`version-control.md`](./version-control.md) |
| `crates/kubiq/src/state/help.rs` | [`wip/help.md`](../wip/help.md) |
| `crates/kubiq/src/state/html_engine.rs` | [`features/chat.md`](../features/chat.md) |
| `crates/kubiq/src/state/html_engine/raster.rs` | [`features/chat.md`](../features/chat.md) |
| `crates/kubiq/src/state/html_engine/takumi.rs` | [`features/chat.md`](../features/chat.md) |
| `crates/kubiq/src/state/image_edit.rs` | [`features/workbench-ide.md`](../features/workbench-ide.md) |
| `crates/kubiq/src/state/item.rs` | [`features/workbench-ide.md`](../features/workbench-ide.md) |
| `crates/kubiq/src/state/items.rs` | [`features/workbench-tasks.md`](../features/workbench-tasks.md) |
| `crates/kubiq/src/state/items_dialogs.rs` | [`features/workbench-tasks.md`](../features/workbench-tasks.md) |
| `crates/kubiq/src/state/kb.rs` | [`wip/kb.md`](../wip/kb.md) |
| `crates/kubiq/src/state/layout.rs` | [`features/workbench-teams.md`](../features/workbench-teams.md), [`inbox/completed/teams-layout-spike.md`](../inbox/completed/teams-layout-spike.md) |
| `crates/kubiq/src/state/logs.rs` | [`features/logs.md`](../features/logs.md) |
| `crates/kubiq/src/state/mission.rs` | [`features/workbench-tasks.md`](../features/workbench-tasks.md) |
| `crates/kubiq/src/state/mod.rs` | [`features/workbench.md`](../features/workbench.md) |
| `crates/kubiq/src/state/nav.rs` | [`features/workbench.md`](../features/workbench.md) |
| `crates/kubiq/src/state/nav/text.rs` | [`features/workbench.md`](../features/workbench.md), [`inbox/completed/teams-cross-project.md`](../inbox/completed/teams-cross-project.md) |
| `crates/kubiq/src/state/navigator.rs` | [`features/workbench.md`](../features/workbench.md) |
| `crates/kubiq/src/state/new_agent.rs` | [`features/workbench-agents.md`](../features/workbench-agents.md) |
| `crates/kubiq/src/state/new_mission.rs` | [`features/workbench-tasks.md`](../features/workbench-tasks.md) |
| `crates/kubiq/src/state/node.rs` | [`features/workbench-ide.md`](../features/workbench-ide.md) |
| `crates/kubiq/src/state/notebook.rs` | [`features/workbench-cells.md`](../features/workbench-cells.md) |
| `crates/kubiq/src/state/notebook_charts.rs` | [`features/workbench-cells.md`](../features/workbench-cells.md) |
| `crates/kubiq/src/state/notebook_widgets.rs` | [`features/workbench-cells.md`](../features/workbench-cells.md) |
| `crates/kubiq/src/state/notifications.rs` | [`features/notifications.md`](../features/notifications.md) |
| `crates/kubiq/src/state/onboarding.rs` | [`features/onboarding.md`](../features/onboarding.md), [`features/workbench.md`](../features/workbench.md) |
| `crates/kubiq/src/state/overlay.rs` | [`ui-and-design.md`](./ui-and-design.md) |
| `crates/kubiq/src/state/pack.rs` | [`features/workbench-teams.md`](../features/workbench-teams.md) |
| `crates/kubiq/src/state/pictures.rs` | [`features/workbench-ide.md`](../features/workbench-ide.md) |
| `crates/kubiq/src/state/plan.rs` | [`features/workbench-tasks.md`](../features/workbench-tasks.md) |
| `crates/kubiq/src/state/policy.rs` | [`features/workbench.md`](../features/workbench.md) |
| `crates/kubiq/src/state/prefs.rs` | [`features/chat.md`](../features/chat.md), [`features/onboarding.md`](../features/onboarding.md), [`features/workbench.md`](../features/workbench.md), [`ui-and-design.md`](./ui-and-design.md) |
| `crates/kubiq/src/state/providers.rs` | [`features/workbench-tasks.md`](../features/workbench-tasks.md) |
| `crates/kubiq/src/state/providers_page.rs` | [`features/workbench-tasks.md`](../features/workbench-tasks.md) |
| `crates/kubiq/src/state/pulls.rs` | [`features/workbench-tasks.md`](../features/workbench-tasks.md) |
| `crates/kubiq/src/state/quick_open.rs` | [`features/workbench.md`](../features/workbench.md) |
| `crates/kubiq/src/state/remote.rs` | [`features/workbench.md`](../features/workbench.md), [`architecture.md`](./architecture.md) |
| `crates/kubiq/src/state/route.rs` | [`features/workbench-teams.md`](../features/workbench-teams.md) |
| `crates/kubiq/src/state/run_picker.rs` | [`features/workbench.md`](../features/workbench.md) |
| `crates/kubiq/src/state/runbook.rs` | [`features/workbench-runbooks.md`](../features/workbench-runbooks.md) |
| `crates/kubiq/src/state/scene.rs` | [`features/workbench-ide.md`](../features/workbench-ide.md) |
| `crates/kubiq/src/state/script.rs` | [`features/workbench-sink.md`](../features/workbench-sink.md) |
| `crates/kubiq/src/state/settings.rs` | [`features/connectors.md`](../features/connectors.md), [`features/panes-and-terminals.md`](../features/panes-and-terminals.md), [`features/workbench.md`](../features/workbench.md) |
| `crates/kubiq/src/state/shapes.rs` | [`features/workbench-teams.md`](../features/workbench-teams.md), [`inbox/completed/teams-layout-spike.md`](../inbox/completed/teams-layout-spike.md) |
| `crates/kubiq/src/state/sink.rs` | [`features/workbench-sink.md`](../features/workbench-sink.md) |
| `crates/kubiq/src/state/stats.rs` | [`features/stats.md`](../features/stats.md) |
| `crates/kubiq/src/state/status.rs` | [`features/workbench-agents.md`](../features/workbench-agents.md) |
| `crates/kubiq/src/state/store/mod.rs` | [`features/workbench.md`](../features/workbench.md) |
| `crates/kubiq/src/state/tasksrc.rs` | [`features/workbench-tasks.md`](../features/workbench-tasks.md), [`inbox/partial/task-sources-proposal.md`](../inbox/partial/task-sources-proposal.md) |
| `crates/kubiq/src/state/teams.rs` | [`features/workbench-teams.md`](../features/workbench-teams.md), [`inbox/completed/subagent-status-dictionaries-and-hexagon.md`](../inbox/completed/subagent-status-dictionaries-and-hexagon.md), [`inbox/completed/teams-cross-project.md`](../inbox/completed/teams-cross-project.md) |
| `crates/kubiq/src/state/teamsim.rs` | [`features/workbench-sink.md`](../features/workbench-sink.md), [`features/workbench-teams.md`](../features/workbench-teams.md), [`inbox/completed/teams-layout-spike.md`](../inbox/completed/teams-layout-spike.md) |
| `crates/kubiq/src/state/token_usage.rs` | [`features/stats.md`](../features/stats.md) |
| `crates/kubiq/src/state/tool_names.rs` | [`features/chat.md`](../features/chat.md) |
| `crates/kubiq/src/state/transcript_find.rs` | [`features/chat.md`](../features/chat.md) |
| `crates/kubiq/src/state/tree.rs` | [`features/workbench-ide.md`](../features/workbench-ide.md) |
| `crates/kubiq/src/state/ui_id.rs` | [`help/coverage.md`](../help/coverage.md), [`wip/in-place-help.md`](../wip/in-place-help.md) |
| `crates/kubiq/src/state/updates.rs` | [`features/workbench.md`](../features/workbench.md) |
| `crates/kubiq/src/state/viewport.rs` | [`features/workbench-ide.md`](../features/workbench-ide.md) |
| `crates/kubiq/src/state/vim/mod.rs` | [`features/workbench.md`](../features/workbench.md) |
| `crates/kubiq/src/state/vim/motion.rs` | [`features/workbench.md`](../features/workbench.md) |
| `crates/kubiq/src/state/vim/object.rs` | [`features/workbench.md`](../features/workbench.md) |
| `crates/kubiq/src/state/vim/search.rs` | [`features/workbench.md`](../features/workbench.md) |
| `crates/kubiq/src/state/vim/step.rs` | [`features/workbench.md`](../features/workbench.md) |
| `crates/kubiq/src/state/wbs.rs` | [`features/workbench-tasks.md`](../features/workbench-tasks.md) |
| `crates/kubiq/src/state/web_panel.rs` | [`features/workbench-ide.md`](../features/workbench-ide.md), [`inbox/completed/web-panel-phase45.md`](../inbox/completed/web-panel-phase45.md) |
| `crates/kubiq/src/state/when.rs` | [`features/workbench.md`](../features/workbench.md) |
| `crates/kubiq/src/state/windows.rs` | [`features/workbench.md`](../features/workbench.md), [`architecture.md`](./architecture.md) |
| `crates/kubiq/src/state/work.rs` | [`features/chat.md`](../features/chat.md), [`features/workbench-tasks.md`](../features/workbench-tasks.md), [`features/workbench.md`](../features/workbench.md) |
| `crates/kubiq/src/state/workbench.rs` | [`features/panes-and-terminals.md`](../features/panes-and-terminals.md), [`features/workbench-agents.md`](../features/workbench-agents.md), [`features/workbench.md`](../features/workbench.md), [`inbox/completed/agent-vocabulary.md`](../inbox/completed/agent-vocabulary.md), [`inbox/completed/web-panel-phase6.md`](../inbox/completed/web-panel-phase6.md) |
| `crates/kubiq/src/state/workspace.rs` | [`features/workbench.md`](../features/workbench.md) |
| `crates/kubiq/src/state/zoom.rs` | [`features/workbench-ide.md`](../features/workbench-ide.md) |
| `crates/kubiq/src/theme.rs` | [`ui-and-design.md`](./ui-and-design.md) |
| `crates/kubiq/src/ui/a2ui.rs` | [`features/workbench-sink.md`](../features/workbench-sink.md) |
| `crates/kubiq/src/ui/a2ui/chart.rs` | [`features/workbench-sink.md`](../features/workbench-sink.md) |
| `crates/kubiq/src/ui/a2ui/controls.rs` | [`features/workbench-sink.md`](../features/workbench-sink.md) |
| `crates/kubiq/src/ui/a2ui/display.rs` | [`features/workbench-sink.md`](../features/workbench-sink.md) |
| `crates/kubiq/src/ui/a2ui/icons.rs` | [`features/workbench-sink.md`](../features/workbench-sink.md) |
| `crates/kubiq/src/ui/a2ui/layout.rs` | [`features/workbench-sink.md`](../features/workbench-sink.md) |
| `crates/kubiq/src/ui/a2ui/path.rs` | [`features/workbench-sink.md`](../features/workbench-sink.md) |
| `crates/kubiq/src/ui/a2ui/registry.rs` | [`features/workbench-sink.md`](../features/workbench-sink.md) |
| `crates/kubiq/src/ui/a2ui/svg.rs` | [`features/workbench-sink.md`](../features/workbench-sink.md) |
| `crates/kubiq/src/ui/a2ui/table.rs` | [`features/workbench-sink.md`](../features/workbench-sink.md) |
| `crates/kubiq/src/ui/a2ui/text.rs` | [`features/workbench-sink.md`](../features/workbench-sink.md) |
| `crates/kubiq/src/ui/a2ui/tone.rs` | [`features/workbench-sink.md`](../features/workbench-sink.md) |
| `crates/kubiq/src/ui/a2ui/tree.rs` | [`features/workbench-sink.md`](../features/workbench-sink.md) |
| `crates/kubiq/src/ui/about.rs` | [`features/workbench.md`](../features/workbench.md) |
| `crates/kubiq/src/ui/acp_capabilities.rs` | [`features/chat.md`](../features/chat.md), [`features/workbench.md`](../features/workbench.md), [`components.md`](./components.md) |
| `crates/kubiq/src/ui/agents/column.rs` | [`features/workbench-agents.md`](../features/workbench-agents.md), [`inbox/completed/agent-vocabulary.md`](../inbox/completed/agent-vocabulary.md), [`inbox/completed/subagent-status-dictionaries-and-hexagon.md`](../inbox/completed/subagent-status-dictionaries-and-hexagon.md) |
| `crates/kubiq/src/ui/agents/mod.rs` | [`features/chat.md`](../features/chat.md), [`features/workbench-agents.md`](../features/workbench-agents.md) |
| `crates/kubiq/src/ui/agents/sidebar.rs` | [`features/workbench-agents.md`](../features/workbench-agents.md) |
| `crates/kubiq/src/ui/all_projects.rs` | [`features/workbench.md`](../features/workbench.md) |
| `crates/kubiq/src/ui/api/mod.rs` | [`features/workbench-api.md`](../features/workbench-api.md) |
| `crates/kubiq/src/ui/ask.rs` | [`features/chat.md`](../features/chat.md) |
| `crates/kubiq/src/ui/board/detail.rs` | [`features/workbench-tasks.md`](../features/workbench-tasks.md) |
| `crates/kubiq/src/ui/board/form.rs` | [`features/workbench-tasks.md`](../features/workbench-tasks.md) |
| `crates/kubiq/src/ui/board/linked.rs` | [`features/workbench-tasks.md`](../features/workbench-tasks.md) |
| `crates/kubiq/src/ui/board/mod.rs` | [`features/workbench-tasks.md`](../features/workbench-tasks.md), [`ui-and-design.md`](./ui-and-design.md) |
| `crates/kubiq/src/ui/browser.rs` | [`features/workbench.md`](../features/workbench.md) |
| `crates/kubiq/src/ui/catalog.rs` | [`features/workbench.md`](../features/workbench.md), [`inbox/completed/settings-ux.md`](../inbox/completed/settings-ux.md) |
| `crates/kubiq/src/ui/cells/find.rs` | [`features/workbench-cells.md`](../features/workbench-cells.md) |
| `crates/kubiq/src/ui/cells/frame.rs` | [`features/workbench-cells.md`](../features/workbench-cells.md) |
| `crates/kubiq/src/ui/cells/keys.rs` | [`features/workbench-cells.md`](../features/workbench-cells.md) |
| `crates/kubiq/src/ui/cells/list.rs` | [`features/workbench-cells.md`](../features/workbench-cells.md) |
| `crates/kubiq/src/ui/cells/minimap.rs` | [`features/workbench-cells.md`](../features/workbench-cells.md) |
| `crates/kubiq/src/ui/cells/mod.rs` | [`features/workbench-cells.md`](../features/workbench-cells.md) |
| `crates/kubiq/src/ui/cells/navigator.rs` | [`features/workbench-cells.md`](../features/workbench-cells.md) |
| `crates/kubiq/src/ui/cells/page.rs` | [`features/workbench-cells.md`](../features/workbench-cells.md) |
| `crates/kubiq/src/ui/cells/settings.rs` | [`features/workbench-cells.md`](../features/workbench-cells.md) |
| `crates/kubiq/src/ui/cells/zoom.rs` | [`features/workbench-cells.md`](../features/workbench-cells.md) |
| `crates/kubiq/src/ui/chat/mod.rs` | [`features/chat.md`](../features/chat.md) |
| `crates/kubiq/src/ui/chat/sidebar.rs` | [`features/chat.md`](../features/chat.md), [`inbox/completed/agent-vocabulary.md`](../inbox/completed/agent-vocabulary.md) |
| `crates/kubiq/src/ui/clone.rs` | [`features/workbench.md`](../features/workbench.md), [`inbox/completed/clone-a-project.md`](../inbox/completed/clone-a-project.md) |
| `crates/kubiq/src/ui/connect.rs` | [`features/connectors.md`](../features/connectors.md) |
| `crates/kubiq/src/ui/conversation/canvas.rs` | [`features/chat.md`](../features/chat.md) |
| `crates/kubiq/src/ui/conversation/fence.rs` | [`features/chat.md`](../features/chat.md) |
| `crates/kubiq/src/ui/conversation/figure.rs` | [`features/chat.md`](../features/chat.md) |
| `crates/kubiq/src/ui/conversation/find.rs` | [`features/chat.md`](../features/chat.md) |
| `crates/kubiq/src/ui/conversation/info.rs` | [`features/chat.md`](../features/chat.md) |
| `crates/kubiq/src/ui/conversation/lineage.rs` | [`features/chat.md`](../features/chat.md), [`features/workbench-agents.md`](../features/workbench-agents.md) |
| `crates/kubiq/src/ui/conversation/mod.rs` | [`features/chat.md`](../features/chat.md), [`features/workbench-agents.md`](../features/workbench-agents.md), [`inbox/completed/agent-setup.md`](../inbox/completed/agent-setup.md), [`inbox/completed/agent-vocabulary.md`](../inbox/completed/agent-vocabulary.md), [`inbox/completed/subagent-status-dictionaries-and-hexagon.md`](../inbox/completed/subagent-status-dictionaries-and-hexagon.md), [`components.md`](./components.md), [`ui-and-design.md`](./ui-and-design.md) |
| `crates/kubiq/src/ui/db/admin.rs` | [`features/workbench-db-advanced.md`](../features/workbench-db-advanced.md) |
| `crates/kubiq/src/ui/db/analyzer.rs` | [`features/workbench-db-plan.md`](../features/workbench-db-plan.md) |
| `crates/kubiq/src/ui/db/analyzer/raw_text.rs` | [`features/workbench-db-plan.md`](../features/workbench-db-plan.md) |
| `crates/kubiq/src/ui/db/analyzer/showplan.rs` | [`features/workbench-db-plan.md`](../features/workbench-db-plan.md) |
| `crates/kubiq/src/ui/db/conn_form.rs` | [`features/workbench-db.md`](../features/workbench-db.md) |
| `crates/kubiq/src/ui/db/copy.rs` | [`features/workbench-db-advanced.md`](../features/workbench-db-advanced.md) |
| `crates/kubiq/src/ui/db/docs.rs` | [`features/workbench-db.md`](../features/workbench-db.md) |
| `crates/kubiq/src/ui/db/explorer.rs` | [`features/workbench-db.md`](../features/workbench-db.md) |
| `crates/kubiq/src/ui/db/item.rs` | [`features/workbench-db-advanced.md`](../features/workbench-db-advanced.md) |
| `crates/kubiq/src/ui/db/jobs.rs` | [`features/workbench-db-advanced.md`](../features/workbench-db-advanced.md) |
| `crates/kubiq/src/ui/db/maintenance.rs` | [`features/workbench-db-advanced.md`](../features/workbench-db-advanced.md) |
| `crates/kubiq/src/ui/db/mod.rs` | [`features/workbench-db.md`](../features/workbench-db.md) |
| `crates/kubiq/src/ui/db/ms_props.rs` | [`features/workbench-db-advanced.md`](../features/workbench-db-advanced.md) |
| `crates/kubiq/src/ui/db/ms_roles.rs` | [`features/workbench-db-advanced.md`](../features/workbench-db-advanced.md) |
| `crates/kubiq/src/ui/db/object.rs` | [`features/workbench-db-advanced.md`](../features/workbench-db-advanced.md) |
| `crates/kubiq/src/ui/db/queries.rs` | [`features/workbench-db.md`](../features/workbench-db.md) |
| `crates/kubiq/src/ui/db/roles.rs` | [`features/workbench-db-advanced.md`](../features/workbench-db-advanced.md) |
| `crates/kubiq/src/ui/db/settings.rs` | [`features/workbench-db.md`](../features/workbench-db.md) |
| `crates/kubiq/src/ui/db/sql.rs` | [`features/workbench-db.md`](../features/workbench-db.md) |
| `crates/kubiq/src/ui/db/table.rs` | [`features/workbench-db.md`](../features/workbench-db.md) |
| `crates/kubiq/src/ui/db/table_edit.rs` | [`features/workbench-db-advanced.md`](../features/workbench-db-advanced.md) |
| `crates/kubiq/src/ui/db/table_props.rs` | [`features/workbench-db-advanced.md`](../features/workbench-db-advanced.md) |
| `crates/kubiq/src/ui/db/utility.rs` | [`features/workbench-db-advanced.md`](../features/workbench-db-advanced.md) |
| `crates/kubiq/src/ui/devtools.rs` | [`features/workbench.md`](../features/workbench.md) |
| `crates/kubiq/src/ui/dock/mod.rs` | [`features/panes-and-terminals.md`](../features/panes-and-terminals.md), [`features/stats.md`](../features/stats.md), [`features/workbench.md`](../features/workbench.md), [`ui-and-design.md`](./ui-and-design.md) |
| `crates/kubiq/src/ui/dock/skin.rs` | [`features/chat.md`](../features/chat.md), [`features/panes-and-terminals.md`](../features/panes-and-terminals.md), [`features/workbench.md`](../features/workbench.md), [`ui-and-design.md`](./ui-and-design.md) |
| `crates/kubiq/src/ui/document.rs` | [`features/workbench-tasks.md`](../features/workbench-tasks.md) |
| `crates/kubiq/src/ui/editor.rs` | [`features/workbench-ide.md`](../features/workbench-ide.md), [`components.md`](./components.md) |
| `crates/kubiq/src/ui/empty.rs` | [`features/workbench.md`](../features/workbench.md) |
| `crates/kubiq/src/ui/engine.rs` | [`ui-and-design.md`](./ui-and-design.md) |
| `crates/kubiq/src/ui/explorer.rs` | [`features/workbench-ide.md`](../features/workbench-ide.md), [`ui-and-design.md`](./ui-and-design.md) |
| `crates/kubiq/src/ui/feedback.rs` | [`features/workbench-ide.md`](../features/workbench-ide.md) |
| `crates/kubiq/src/ui/file_dialog.rs` | [`features/workbench-ide.md`](../features/workbench-ide.md), [`inbox/completed/web-panel-phase6.md`](../inbox/completed/web-panel-phase6.md), [`components.md`](./components.md), [`wip/kb.md`](../wip/kb.md) |
| `crates/kubiq/src/ui/file_picker.rs` | [`features/workbench.md`](../features/workbench.md), [`components.md`](./components.md), [`ui-and-design.md`](./ui-and-design.md) |
| `crates/kubiq/src/ui/git/changes.rs` | [`features/workbench-git.md`](../features/workbench-git.md) |
| `crates/kubiq/src/ui/git/diff.rs` | [`features/workbench-git.md`](../features/workbench-git.md), [`components.md`](./components.md) |
| `crates/kubiq/src/ui/git/history.rs` | [`features/workbench-git.md`](../features/workbench-git.md) |
| `crates/kubiq/src/ui/git/mod.rs` | [`features/workbench-git.md`](../features/workbench-git.md), [`ui-and-design.md`](./ui-and-design.md) |
| `crates/kubiq/src/ui/git/refs.rs` | [`features/workbench-git.md`](../features/workbench-git.md) |
| `crates/kubiq/src/ui/help/mod.rs` | [`wip/help.md`](../wip/help.md) |
| `crates/kubiq/src/ui/help_target.rs` | [`wip/in-place-help.md`](../wip/in-place-help.md) |
| `crates/kubiq/src/ui/hidden_agents_menu.rs` | [`features/panes-and-terminals.md`](../features/panes-and-terminals.md), [`features/workbench.md`](../features/workbench.md) |
| `crates/kubiq/src/ui/ident.rs` | [`wip/in-place-help.md`](../wip/in-place-help.md) |
| `crates/kubiq/src/ui/item.rs` | [`features/workbench-ide.md`](../features/workbench-ide.md) |
| `crates/kubiq/src/ui/items/dialogs.rs` | [`features/workbench-tasks.md`](../features/workbench-tasks.md) |
| `crates/kubiq/src/ui/items/mod.rs` | [`features/workbench-tasks.md`](../features/workbench-tasks.md) |
| `crates/kubiq/src/ui/items/preview.rs` | [`features/workbench-tasks.md`](../features/workbench-tasks.md) |
| `crates/kubiq/src/ui/kb/mod.rs` | [`inbox/completed/db-explorer.md`](../inbox/completed/db-explorer.md), [`components.md`](./components.md), [`wip/kb.md`](../wip/kb.md) |
| `crates/kubiq/src/ui/kb/password.rs` | [`wip/kb.md`](../wip/kb.md) |
| `crates/kubiq/src/ui/kb/source_form.rs` | [`wip/kb.md`](../wip/kb.md) |
| `crates/kubiq/src/ui/kit/blocks.rs` | [`features/workbench-sink.md`](../features/workbench-sink.md), [`inbox/completed/teams-layout-spike.md`](../inbox/completed/teams-layout-spike.md), [`ui-and-design.md`](./ui-and-design.md) |
| `crates/kubiq/src/ui/kit/canvas.rs` | [`ui-and-design.md`](./ui-and-design.md) |
| `crates/kubiq/src/ui/kit/colour.rs` | [`ui-and-design.md`](./ui-and-design.md) |
| `crates/kubiq/src/ui/kit/controls.rs` | [`features/workbench.md`](../features/workbench.md), [`inbox/completed/settings-ux.md`](../inbox/completed/settings-ux.md), [`ui-and-design.md`](./ui-and-design.md) |
| `crates/kubiq/src/ui/kit/files.rs` | [`features/workbench-ide.md`](../features/workbench-ide.md), [`ui-and-design.md`](./ui-and-design.md) |
| `crates/kubiq/src/ui/kit/menu.rs` | [`features/workbench-sink.md`](../features/workbench-sink.md), [`features/workbench-teams.md`](../features/workbench-teams.md), [`inbox/completed/clone-a-project.md`](../inbox/completed/clone-a-project.md), [`inbox/completed/teams-cross-project.md`](../inbox/completed/teams-cross-project.md), [`components.md`](./components.md), [`ui-and-design.md`](./ui-and-design.md) |
| `crates/kubiq/src/ui/kit/mod.rs` | [`components.md`](./components.md), [`ui-and-design.md`](./ui-and-design.md) |
| `crates/kubiq/src/ui/kit/overlay.rs` | [`features/onboarding.md`](../features/onboarding.md), [`ui-and-design.md`](./ui-and-design.md) |
| `crates/kubiq/src/ui/kit/popover.rs` | [`components.md`](./components.md), [`ui-and-design.md`](./ui-and-design.md) |
| `crates/kubiq/src/ui/kit/ribbon.rs` | [`ui-and-design.md`](./ui-and-design.md) |
| `crates/kubiq/src/ui/kit/settings.rs` | [`features/workbench.md`](../features/workbench.md), [`inbox/completed/settings-ux.md`](../inbox/completed/settings-ux.md), [`ui-and-design.md`](./ui-and-design.md) |
| `crates/kubiq/src/ui/kit/strip.rs` | [`ui-and-design.md`](./ui-and-design.md) |
| `crates/kubiq/src/ui/kit/tree.rs` | [`components.md`](./components.md) |
| `crates/kubiq/src/ui/logs.rs` | [`features/logs.md`](../features/logs.md), [`features/workbench.md`](../features/workbench.md) |
| `crates/kubiq/src/ui/mark.rs` | [`features/workbench-ide.md`](../features/workbench-ide.md), [`ui-and-design.md`](./ui-and-design.md) |
| `crates/kubiq/src/ui/mdview/annotation.rs` | [`features/workbench-tasks.md`](../features/workbench-tasks.md) |
| `crates/kubiq/src/ui/mdview/blockedit.rs` | [`features/workbench-ide.md`](../features/workbench-ide.md) |
| `crates/kubiq/src/ui/mdview/blocks.rs` | [`features/workbench-ide.md`](../features/workbench-ide.md) |
| `crates/kubiq/src/ui/mdview/minimap.rs` | [`features/workbench-ide.md`](../features/workbench-ide.md) |
| `crates/kubiq/src/ui/mdview/outline.rs` | [`features/workbench-ide.md`](../features/workbench-ide.md) |
| `crates/kubiq/src/ui/mdview/prose.rs` | [`features/workbench-ide.md`](../features/workbench-ide.md) |
| `crates/kubiq/src/ui/mdview/search.rs` | [`features/workbench-ide.md`](../features/workbench-ide.md) |
| `crates/kubiq/src/ui/mdview/selection.rs` | [`features/workbench-ide.md`](../features/workbench-ide.md) |
| `crates/kubiq/src/ui/mdview/view.rs` | [`features/workbench-ide.md`](../features/workbench-ide.md) |
| `crates/kubiq/src/ui/mdview/zoom.rs` | [`features/workbench-ide.md`](../features/workbench-ide.md) |
| `crates/kubiq/src/ui/menus.rs` | [`features/panes-and-terminals.md`](../features/panes-and-terminals.md), [`features/workbench.md`](../features/workbench.md) |
| `crates/kubiq/src/ui/mission/full.rs` | [`features/workbench-tasks.md`](../features/workbench-tasks.md) |
| `crates/kubiq/src/ui/mission/menu.rs` | [`features/workbench-tasks.md`](../features/workbench-tasks.md) |
| `crates/kubiq/src/ui/mission/mod.rs` | [`features/workbench-tasks.md`](../features/workbench-tasks.md) |
| `crates/kubiq/src/ui/mission/note.rs` | [`features/workbench-tasks.md`](../features/workbench-tasks.md) |
| `crates/kubiq/src/ui/mission/panel.rs` | [`features/workbench-tasks.md`](../features/workbench-tasks.md) |
| `crates/kubiq/src/ui/mission/settings.rs` | [`features/workbench-tasks.md`](../features/workbench-tasks.md) |
| `crates/kubiq/src/ui/mission/wbs.rs` | [`features/workbench-tasks.md`](../features/workbench-tasks.md), [`ui-and-design.md`](./ui-and-design.md) |
| `crates/kubiq/src/ui/mod.rs` | [`ui-and-design.md`](./ui-and-design.md) |
| `crates/kubiq/src/ui/navigator.rs` | [`features/workbench.md`](../features/workbench.md), [`ui-and-design.md`](./ui-and-design.md) |
| `crates/kubiq/src/ui/new_agent.rs` | [`features/workbench-agents.md`](../features/workbench-agents.md) |
| `crates/kubiq/src/ui/new_mission.rs` | [`features/workbench-tasks.md`](../features/workbench-tasks.md) |
| `crates/kubiq/src/ui/new_pane_menu.rs` | [`features/panes-and-terminals.md`](../features/panes-and-terminals.md) |
| `crates/kubiq/src/ui/new_project_menu.rs` | [`features/workbench.md`](../features/workbench.md) |
| `crates/kubiq/src/ui/notebook/actions.rs` | [`features/workbench-cells.md`](../features/workbench-cells.md) |
| `crates/kubiq/src/ui/notebook/chart.rs` | [`features/workbench-cells.md`](../features/workbench-cells.md) |
| `crates/kubiq/src/ui/notebook/editing.rs` | [`features/workbench-cells.md`](../features/workbench-cells.md) |
| `crates/kubiq/src/ui/notebook/header.rs` | [`features/workbench-cells.md`](../features/workbench-cells.md) |
| `crates/kubiq/src/ui/notebook/mod.rs` | [`features/workbench-cells.md`](../features/workbench-cells.md) |
| `crates/kubiq/src/ui/notebook/outputs.rs` | [`features/workbench-cells.md`](../features/workbench-cells.md) |
| `crates/kubiq/src/ui/notebook/table.rs` | [`features/workbench-cells.md`](../features/workbench-cells.md) |
| `crates/kubiq/src/ui/notebook/widgets.rs` | [`features/workbench-cells.md`](../features/workbench-cells.md) |
| `crates/kubiq/src/ui/notifications.rs` | [`features/notifications.md`](../features/notifications.md) |
| `crates/kubiq/src/ui/onboarding/agent_setup.rs` | [`features/onboarding.md`](../features/onboarding.md) |
| `crates/kubiq/src/ui/onboarding/flows.rs` | [`features/onboarding.md`](../features/onboarding.md) |
| `crates/kubiq/src/ui/onboarding/mod.rs` | [`features/onboarding.md`](../features/onboarding.md), [`ui-and-design.md`](./ui-and-design.md) |
| `crates/kubiq/src/ui/outline.rs` | [`features/workbench.md`](../features/workbench.md), [`ui-and-design.md`](./ui-and-design.md) |
| `crates/kubiq/src/ui/overflow_menu.rs` | [`features/workbench.md`](../features/workbench.md) |
| `crates/kubiq/src/ui/policy.rs` | [`features/workbench.md`](../features/workbench.md), [`inbox/completed/settings-ux.md`](../inbox/completed/settings-ux.md) |
| `crates/kubiq/src/ui/project_face.rs` | [`features/workbench.md`](../features/workbench.md) |
| `crates/kubiq/src/ui/project_menu.rs` | [`features/workbench.md`](../features/workbench.md) |
| `crates/kubiq/src/ui/providers/page.rs` | [`features/workbench-tasks.md`](../features/workbench-tasks.md) |
| `crates/kubiq/src/ui/providers/ways.rs` | [`features/workbench-tasks.md`](../features/workbench-tasks.md) |
| `crates/kubiq/src/ui/pulls/draft.rs` | [`features/workbench-tasks.md`](../features/workbench-tasks.md) |
| `crates/kubiq/src/ui/pulls/mod.rs` | [`features/workbench-tasks.md`](../features/workbench-tasks.md) |
| `crates/kubiq/src/ui/rail.rs` | [`features/workbench.md`](../features/workbench.md), [`inbox/completed/db-explorer.md`](../inbox/completed/db-explorer.md), [`wip/in-place-help.md`](../wip/in-place-help.md) |
| `crates/kubiq/src/ui/remote_connect.rs` | [`features/drone.md`](../features/drone.md), [`features/workbench.md`](../features/workbench.md) |
| `crates/kubiq/src/ui/remote_hosts.rs` | [`ui-and-design.md`](./ui-and-design.md) |
| `crates/kubiq/src/ui/ribbon.rs` | [`features/workbench-git.md`](../features/workbench-git.md), [`features/workbench.md`](../features/workbench.md), [`ui-and-design.md`](./ui-and-design.md) |
| `crates/kubiq/src/ui/run_tool_menu.rs` | [`features/workbench.md`](../features/workbench.md) |
| `crates/kubiq/src/ui/runbook/actions.rs` | [`features/workbench-runbooks.md`](../features/workbench-runbooks.md) |
| `crates/kubiq/src/ui/runbook/body.rs` | [`features/workbench-runbooks.md`](../features/workbench-runbooks.md) |
| `crates/kubiq/src/ui/runbook/cell.rs` | [`features/workbench-runbooks.md`](../features/workbench-runbooks.md) |
| `crates/kubiq/src/ui/runbook/editing.rs` | [`features/workbench-runbooks.md`](../features/workbench-runbooks.md) |
| `crates/kubiq/src/ui/runbook/find.rs` | [`features/workbench-runbooks.md`](../features/workbench-runbooks.md) |
| `crates/kubiq/src/ui/runbook/header.rs` | [`features/workbench-runbooks.md`](../features/workbench-runbooks.md) |
| `crates/kubiq/src/ui/runbook/menu.rs` | [`features/workbench-runbooks.md`](../features/workbench-runbooks.md) |
| `crates/kubiq/src/ui/runbook/minimap.rs` | [`features/workbench-runbooks.md`](../features/workbench-runbooks.md) |
| `crates/kubiq/src/ui/runbook/mod.rs` | [`features/workbench-runbooks.md`](../features/workbench-runbooks.md) |
| `crates/kubiq/src/ui/runbook/navigator.rs` | [`features/workbench-runbooks.md`](../features/workbench-runbooks.md) |
| `crates/kubiq/src/ui/runbook/prose.rs` | [`features/workbench-runbooks.md`](../features/workbench-runbooks.md) |
| `crates/kubiq/src/ui/runbook/runs.rs` | [`features/workbench-runbooks.md`](../features/workbench-runbooks.md) |
| `crates/kubiq/src/ui/search.rs` | [`features/workbench.md`](../features/workbench.md) |
| `crates/kubiq/src/ui/settings.rs` | [`features/connectors.md`](../features/connectors.md), [`features/drone.md`](../features/drone.md), [`features/workbench.md`](../features/workbench.md), [`inbox/completed/settings-ux.md`](../inbox/completed/settings-ux.md), [`components.md`](./components.md), [`indexing.md`](./indexing.md), [`ui-and-design.md`](./ui-and-design.md) |
| `crates/kubiq/src/ui/shell.rs` | [`features/panes-and-terminals.md`](../features/panes-and-terminals.md), [`features/workbench.md`](../features/workbench.md), [`inbox/completed/web-panel-phase6.md`](../inbox/completed/web-panel-phase6.md), [`ui-and-design.md`](./ui-and-design.md) |
| `crates/kubiq/src/ui/sink/a2ui.rs` | [`features/workbench-sink.md`](../features/workbench-sink.md) |
| `crates/kubiq/src/ui/sink/docs.rs` | [`features/workbench-sink.md`](../features/workbench-sink.md) |
| `crates/kubiq/src/ui/sink/ext_demo.rs` | [`features/workbench-sink.md`](../features/workbench-sink.md), [`features/workbench.md`](../features/workbench.md) |
| `crates/kubiq/src/ui/sink/files.rs` | [`features/workbench-sink.md`](../features/workbench-sink.md) |
| `crates/kubiq/src/ui/sink/mod.rs` | [`features/workbench-sink.md`](../features/workbench-sink.md) |
| `crates/kubiq/src/ui/sink/project.rs` | [`features/drone.md`](../features/drone.md), [`features/workbench-sink.md`](../features/workbench-sink.md), [`features/workbench.md`](../features/workbench.md), [`inbox/completed/db-explorer.md`](../inbox/completed/db-explorer.md), [`inbox/completed/settings-ux.md`](../inbox/completed/settings-ux.md), [`indexing.md`](./indexing.md), [`wip/kb.md`](../wip/kb.md) |
| `crates/kubiq/src/ui/sink/script.rs` | [`features/workbench-sink.md`](../features/workbench-sink.md) |
| `crates/kubiq/src/ui/sink/settings.rs` | [`features/workbench-sink.md`](../features/workbench-sink.md) |
| `crates/kubiq/src/ui/sink/style.rs` | [`features/workbench-sink.md`](../features/workbench-sink.md), [`ui-and-design.md`](./ui-and-design.md) |
| `crates/kubiq/src/ui/sink/teamsim.rs` | [`features/workbench-sink.md`](../features/workbench-sink.md), [`features/workbench-teams.md`](../features/workbench-teams.md), [`inbox/completed/teams-layout-spike.md`](../inbox/completed/teams-layout-spike.md) |
| `crates/kubiq/src/ui/size.rs` | [`features/workbench.md`](../features/workbench.md), [`ui-and-design.md`](./ui-and-design.md) |
| `crates/kubiq/src/ui/spaces/code.rs` | [`features/workbench-spaces.md`](../features/workbench-spaces.md) |
| `crates/kubiq/src/ui/spaces/docks.rs` | [`features/workbench-spaces.md`](../features/workbench-spaces.md) |
| `crates/kubiq/src/ui/spaces/hub.rs` | [`features/workbench-spaces.md`](../features/workbench-spaces.md) |
| `crates/kubiq/src/ui/spaces/manifest.rs` | [`features/workbench-spaces.md`](../features/workbench-spaces.md) |
| `crates/kubiq/src/ui/spaces/nsh.rs` | [`features/workbench-spaces.md`](../features/workbench-spaces.md) |
| `crates/kubiq/src/ui/spaces/pick.rs` | [`features/workbench-spaces.md`](../features/workbench-spaces.md) |
| `crates/kubiq/src/ui/spaces/places.rs` | [`features/workbench-spaces.md`](../features/workbench-spaces.md) |
| `crates/kubiq/src/ui/spaces/settings.rs` | [`features/workbench-spaces.md`](../features/workbench-spaces.md) |
| `crates/kubiq/src/ui/spaces/setup.rs` | [`features/workbench-spaces.md`](../features/workbench-spaces.md) |
| `crates/kubiq/src/ui/spaces/step.rs` | [`features/workbench-spaces.md`](../features/workbench-spaces.md) |
| `crates/kubiq/src/ui/spaces/surface.rs` | [`features/workbench-spaces.md`](../features/workbench-spaces.md) |
| `crates/kubiq/src/ui/spaces/view.rs` | [`features/workbench-spaces.md`](../features/workbench-spaces.md) |
| `crates/kubiq/src/ui/stats/kubiq_agent.rs` | [`features/stats.md`](../features/stats.md) |
| `crates/kubiq/src/ui/stats/mod.rs` | [`features/stats.md`](../features/stats.md) |
| `crates/kubiq/src/ui/stats/overview.rs` | [`features/stats.md`](../features/stats.md) |
| `crates/kubiq/src/ui/stats/overview_side.rs` | [`features/stats.md`](../features/stats.md) |
| `crates/kubiq/src/ui/stats/tokens.rs` | [`features/stats.md`](../features/stats.md) |
| `crates/kubiq/src/ui/status_bar.rs` | [`features/workbench.md`](../features/workbench.md) |
| `crates/kubiq/src/ui/store/mod.rs` | [`features/workbench.md`](../features/workbench.md) |
| `crates/kubiq/src/ui/store/preview.rs` | [`features/workbench.md`](../features/workbench.md) |
| `crates/kubiq/src/ui/tab_menu.rs` | [`features/panes-and-terminals.md`](../features/panes-and-terminals.md), [`features/workbench.md`](../features/workbench.md) |
| `crates/kubiq/src/ui/tasksrc.rs` | [`features/workbench-tasks.md`](../features/workbench-tasks.md), [`inbox/completed/settings-ux.md`](../inbox/completed/settings-ux.md), [`inbox/partial/task-sources-proposal.md`](../inbox/partial/task-sources-proposal.md) |
| `crates/kubiq/src/ui/teams/graph.rs` | [`features/workbench-teams.md`](../features/workbench-teams.md), [`inbox/completed/subagent-status-dictionaries-and-hexagon.md`](../inbox/completed/subagent-status-dictionaries-and-hexagon.md), [`inbox/completed/teams-cross-project.md`](../inbox/completed/teams-cross-project.md), [`inbox/completed/teams-layout-spike.md`](../inbox/completed/teams-layout-spike.md), [`components.md`](./components.md) |
| `crates/kubiq/src/ui/teams/mod.rs` | [`features/workbench-teams.md`](../features/workbench-teams.md), [`inbox/completed/teams-cross-project.md`](../inbox/completed/teams-cross-project.md), [`ui-and-design.md`](./ui-and-design.md) |
| `crates/kubiq/src/ui/teams/status.rs` | [`features/workbench-agents.md`](../features/workbench-agents.md), [`features/workbench-teams.md`](../features/workbench-teams.md), [`ui-and-design.md`](./ui-and-design.md) |
| `crates/kubiq/src/ui/teams/tasks.rs` | [`features/workbench-teams.md`](../features/workbench-teams.md) |
| `crates/kubiq/src/ui/terminal.rs` | [`features/panes-and-terminals.md`](../features/panes-and-terminals.md), [`features/workbench.md`](../features/workbench.md), [`ui-and-design.md`](./ui-and-design.md) |
| `crates/kubiq/src/ui/tests.rs` | [`ui-and-design.md`](./ui-and-design.md) |
| `crates/kubiq/src/ui/titlebar.rs` | [`features/notifications.md`](../features/notifications.md), [`features/workbench.md`](../features/workbench.md), [`ui-and-design.md`](./ui-and-design.md), [`wip/in-place-help.md`](../wip/in-place-help.md) |
| `crates/kubiq/src/ui/tools.rs` | [`features/panes-and-terminals.md`](../features/panes-and-terminals.md), [`inbox/completed/settings-ux.md`](../inbox/completed/settings-ux.md), [`components.md`](./components.md) |
| `crates/kubiq/src/ui/trust.rs` | [`features/workbench.md`](../features/workbench.md) |
| `crates/kubiq/src/ui/tunnels.rs` | [`features/drone.md`](../features/drone.md) |
| `crates/kubiq/src/ui/viewer/diagram.rs` | [`features/workbench-ide.md`](../features/workbench-ide.md), [`inbox/completed/web-panel-phase6.md`](../inbox/completed/web-panel-phase6.md) |
| `crates/kubiq/src/ui/viewer/diff.rs` | [`features/workbench-git.md`](../features/workbench-git.md), [`features/workbench-ide.md`](../features/workbench-ide.md), [`components.md`](./components.md), [`ui-and-design.md`](./ui-and-design.md) |
| `crates/kubiq/src/ui/viewer/image.rs` | [`features/workbench-ide.md`](../features/workbench-ide.md) |
| `crates/kubiq/src/ui/viewer/image_edit.rs` | [`features/workbench-ide.md`](../features/workbench-ide.md) |
| `crates/kubiq/src/ui/viewer/markdown.rs` | [`features/workbench-ide.md`](../features/workbench-ide.md) |
| `crates/kubiq/src/ui/viewer/md_options.rs` | [`features/workbench-ide.md`](../features/workbench-ide.md), [`components.md`](./components.md), [`ui-and-design.md`](./ui-and-design.md) |
| `crates/kubiq/src/ui/viewer/mod.rs` | [`features/workbench-ide.md`](../features/workbench-ide.md), [`inbox/completed/web-panel-phase45.md`](../inbox/completed/web-panel-phase45.md), [`inbox/completed/web-panel-phase6.md`](../inbox/completed/web-panel-phase6.md), [`components.md`](./components.md), [`ui-and-design.md`](./ui-and-design.md) |
| `crates/kubiq/src/ui/viewer/scene.rs` | [`features/workbench-ide.md`](../features/workbench-ide.md), [`ui-and-design.md`](./ui-and-design.md) |
| `crates/kubiq/src/ui/viewer/viewport.rs` | [`features/workbench-ide.md`](../features/workbench-ide.md) |
| `crates/kubiq/src/ui/viewer/web.rs` | [`features/workbench-ide.md`](../features/workbench-ide.md), [`inbox/completed/web-panel-phase6.md`](../inbox/completed/web-panel-phase6.md) |
| `crates/kubiq/src/ui/viewer/zoom_modal.rs` | [`features/workbench-ide.md`](../features/workbench-ide.md) |
| `crates/kubiq/src/ui/web_view.rs` | [`features/workbench-ide.md`](../features/workbench-ide.md), [`features/workbench.md`](../features/workbench.md), [`inbox/completed/web-panel-phase6.md`](../inbox/completed/web-panel-phase6.md) |
| `crates/kubiq/src/ui/work.rs` | [`features/workbench-agents.md`](../features/workbench-agents.md), [`ui-and-design.md`](./ui-and-design.md) |
| `crates/kubiq/src/ui/workspace.rs` | [`features/workbench.md`](../features/workbench.md) |
| `crates/kubiq/src/version.rs` | [`architecture.md`](./architecture.md) |
| `crates/kubiq/src/web_export/archive.rs` | [`inbox/completed/web-panel-phase2.md`](../inbox/completed/web-panel-phase2.md), [`inbox/completed/web-panel-phase45.md`](../inbox/completed/web-panel-phase45.md) |
| `crates/kubiq/src/web_export/assets.rs` | [`inbox/completed/web-panel-phase2.md`](../inbox/completed/web-panel-phase2.md), [`inbox/completed/web-panel-phase45.md`](../inbox/completed/web-panel-phase45.md) |
| `crates/kubiq/src/web_export/bridge.rs` | [`inbox/completed/web-panel-phase2.md`](../inbox/completed/web-panel-phase2.md), [`inbox/completed/web-panel-phase6.md`](../inbox/completed/web-panel-phase6.md) |
| `crates/kubiq/src/web_export/mod.rs` | [`architecture.md`](./architecture.md) |
| `crates/kubiq/src/web_export/routes.rs` | [`inbox/completed/web-panel-phase2.md`](../inbox/completed/web-panel-phase2.md), [`inbox/completed/web-panel-phase45.md`](../inbox/completed/web-panel-phase45.md) |
| `crates/kubiq/src/web_export/server.rs` | [`inbox/completed/web-panel-phase2.md`](../inbox/completed/web-panel-phase2.md) |
| `crates/kubiq/tests/a2ui.rs` | [`features/workbench-sink.md`](../features/workbench-sink.md) |
| `crates/kubiq/tests/agent_setup.rs` | [`features/onboarding.md`](../features/onboarding.md) |
| `crates/kubiq/tests/agents.rs` | [`features/workbench-agents.md`](../features/workbench-agents.md) |
| `crates/kubiq/tests/board.rs` | [`features/workbench-tasks.md`](../features/workbench-tasks.md) |
| `crates/kubiq/tests/bookmarks.rs` | [`features/workbench.md`](../features/workbench.md) |
| `crates/kubiq/tests/canvas.rs` | [`features/chat.md`](../features/chat.md) |
| `crates/kubiq/tests/capture.rs` | [`ui-and-design.md`](./ui-and-design.md) |
| `crates/kubiq/tests/capture/a2ui.rs` | [`features/workbench-sink.md`](../features/workbench-sink.md) |
| `crates/kubiq/tests/catalog.rs` | [`features/workbench.md`](../features/workbench.md) |
| `crates/kubiq/tests/control_overview.rs` | [`features/stats.md`](../features/stats.md) |
| `crates/kubiq/tests/conversation.rs` | [`features/workbench-agents.md`](../features/workbench-agents.md) |
| `crates/kubiq/tests/db_admin.rs` | [`features/workbench-db-advanced.md`](../features/workbench-db-advanced.md) |
| `crates/kubiq/tests/db_object_tab.rs` | [`features/workbench-db-advanced.md`](../features/workbench-db-advanced.md) |
| `crates/kubiq/tests/db_open_file.rs` | [`features/workbench-db.md`](../features/workbench-db.md) |
| `crates/kubiq/tests/db_queries.rs` | [`features/workbench-db.md`](../features/workbench-db.md) |
| `crates/kubiq/tests/diagrams.rs` | [`features/workbench-ide.md`](../features/workbench-ide.md) |
| `crates/kubiq/tests/dismiss.rs` | [`ui-and-design.md`](./ui-and-design.md) |
| `crates/kubiq/tests/dock.rs` | [`features/workbench.md`](../features/workbench.md) |
| `crates/kubiq/tests/explorer.rs` | [`features/workbench-ide.md`](../features/workbench-ide.md) |
| `crates/kubiq/tests/figures.rs` | [`features/chat.md`](../features/chat.md) |
| `crates/kubiq/tests/file_picker.rs` | [`features/workbench.md`](../features/workbench.md) |
| `crates/kubiq/tests/files_changed.rs` | [`features/workbench-ide.md`](../features/workbench-ide.md) |
| `crates/kubiq/tests/git.rs` | [`features/workbench-git.md`](../features/workbench-git.md) |
| `crates/kubiq/tests/image_gestures.rs` | [`features/workbench-ide.md`](../features/workbench-ide.md) |
| `crates/kubiq/tests/kb.rs` | [`wip/kb.md`](../wip/kb.md) |
| `crates/kubiq/tests/mode_restore.rs` | [`features/workbench.md`](../features/workbench.md) |
| `crates/kubiq/tests/nav.rs` | [`features/workbench.md`](../features/workbench.md) |
| `crates/kubiq/tests/nav_text.rs` | [`features/workbench.md`](../features/workbench.md) |
| `crates/kubiq/tests/navigator.rs` | [`features/workbench.md`](../features/workbench.md) |
| `crates/kubiq/tests/new_mission.rs` | [`features/workbench-tasks.md`](../features/workbench-tasks.md) |
| `crates/kubiq/tests/new_project.rs` | [`features/workbench.md`](../features/workbench.md) |
| `crates/kubiq/tests/onboarding.rs` | [`features/onboarding.md`](../features/onboarding.md) |
| `crates/kubiq/tests/plan.rs` | [`features/workbench-tasks.md`](../features/workbench-tasks.md) |
| `crates/kubiq/tests/prefs.rs` | [`features/workbench.md`](../features/workbench.md) |
| `crates/kubiq/tests/providers.rs` | [`features/connectors.md`](../features/connectors.md), [`features/workbench-tasks.md`](../features/workbench-tasks.md) |
| `crates/kubiq/tests/pull_requests.rs` | [`features/workbench-tasks.md`](../features/workbench-tasks.md) |
| `crates/kubiq/tests/quick_open.rs` | [`features/workbench.md`](../features/workbench.md) |
| `crates/kubiq/tests/rail_container.rs` | [`features/workbench.md`](../features/workbench.md) |
| `crates/kubiq/tests/scene.rs` | [`features/workbench-ide.md`](../features/workbench-ide.md) |
| `crates/kubiq/tests/script.rs` | [`features/workbench-sink.md`](../features/workbench-sink.md) |
| `crates/kubiq/tests/settings.rs` | [`features/workbench.md`](../features/workbench.md) |
| `crates/kubiq/tests/settings_container.rs` | [`features/workbench.md`](../features/workbench.md) |
| `crates/kubiq/tests/sink.rs` | [`features/workbench-sink.md`](../features/workbench-sink.md) |
| `crates/kubiq/tests/stats.rs` | [`features/stats.md`](../features/stats.md) |
| `crates/kubiq/tests/tasksrc.rs` | [`features/workbench-tasks.md`](../features/workbench-tasks.md), [`inbox/partial/task-sources-proposal.md`](../inbox/partial/task-sources-proposal.md) |
| `crates/kubiq/tests/teams.rs` | [`features/workbench-teams.md`](../features/workbench-teams.md), [`inbox/completed/teams-cross-project.md`](../inbox/completed/teams-cross-project.md) |
| `crates/kubiq/tests/teams_view.rs` | [`features/workbench-teams.md`](../features/workbench-teams.md) |
| `crates/kubiq/tests/token_usage.rs` | [`features/stats.md`](../features/stats.md) |
| `crates/kubiq/tests/tool_strip.rs` | [`ui-and-design.md`](./ui-and-design.md) |
| `crates/kubiq/tests/ui_id.rs` | [`wip/in-place-help.md`](../wip/in-place-help.md) |
| `crates/kubiq/tests/viewer_container.rs` | [`features/workbench-ide.md`](../features/workbench-ide.md) |
| `crates/kubiq/tests/viewer_kind.rs` | [`features/workbench-ide.md`](../features/workbench-ide.md) |
| `crates/kubiq/tests/viewport.rs` | [`features/workbench-ide.md`](../features/workbench-ide.md) |
| `crates/kubiq/tests/vim.rs` | [`features/workbench.md`](../features/workbench.md) |
| `crates/kubiq/tests/work_items.rs` | [`features/workbench-tasks.md`](../features/workbench-tasks.md) |
| `crates/kubiq/tests/workspaces.rs` | [`features/workbench.md`](../features/workbench.md) |
| `help/manifest.toml` | [`help/coverage.md`](../help/coverage.md), [`help/images.md`](../help/images.md), [`help/structure.md`](../help/structure.md), [`help/style.md`](../help/style.md) |
| `help/onboarding/done.md` | [`features/onboarding.md`](../features/onboarding.md) |
| `help/onboarding/ide-done.md` | [`features/onboarding.md`](../features/onboarding.md) |
| `help/onboarding/ide.md` | [`features/onboarding.md`](../features/onboarding.md) |
| `help/onboarding/tour.md` | [`features/onboarding.md`](../features/onboarding.md) |
| `help/onboarding/welcome.md` | [`features/onboarding.md`](../features/onboarding.md) |
| `vendor/gpui-terminal/Cargo.toml` | [`project-structure.md`](./project-structure.md) |
| `vendor/gpui-terminal/src/clipboard.rs` | [`features/panes-and-terminals.md`](../features/panes-and-terminals.md) |
| `vendor/gpui-terminal/src/event.rs` | [`features/panes-and-terminals.md`](../features/panes-and-terminals.md) |
| `vendor/gpui-terminal/src/input.rs` | [`features/panes-and-terminals.md`](../features/panes-and-terminals.md) |
| `vendor/gpui-terminal/src/mouse.rs` | [`features/panes-and-terminals.md`](../features/panes-and-terminals.md) |
| `vendor/gpui-terminal/src/render.rs` | [`features/panes-and-terminals.md`](../features/panes-and-terminals.md) |
| `vendor/gpui-terminal/src/terminal.rs` | [`features/panes-and-terminals.md`](../features/panes-and-terminals.md) |
| `vendor/gpui-terminal/src/view.rs` | [`features/panes-and-terminals.md`](../features/panes-and-terminals.md) |

## Unanchored

No document's `code_anchors` names these. Restricted to Kubiq's own crates.

| File |
|---|
| `crates/kubiq-host/src/acp.rs` |
| `crates/kubiq-host/src/api/collection.rs` |
| `crates/kubiq-host/src/api/history.rs` |
| `crates/kubiq-host/src/api/secrets.rs` |
| `crates/kubiq-host/src/api/store.rs` |
| `crates/kubiq-host/src/api/tests.rs` |
| `crates/kubiq-host/src/api/tests/send.rs` |
| `crates/kubiq-host/src/api/values.rs` |
| `crates/kubiq-host/src/archify.rs` |
| `crates/kubiq-host/src/assist/apple.rs` |
| `crates/kubiq-host/src/atomic.rs` |
| `crates/kubiq-host/src/canvas/bundle.rs` |
| `crates/kubiq-host/src/canvas/prompt.rs` |
| `crates/kubiq-host/src/canvas/tests.rs` |
| `crates/kubiq-host/src/config.rs` |
| `crates/kubiq-host/src/connectors/http.rs` |
| `crates/kubiq-host/src/coordinator/crew.rs` |
| `crates/kubiq-host/src/coordinator/cross.rs` |
| `crates/kubiq-host/src/crew.rs` |
| `crates/kubiq-host/src/data/cred.rs` |
| `crates/kubiq-host/src/data/mod.rs` |
| `crates/kubiq-host/src/data/registry.rs` |
| `crates/kubiq-host/src/data/secrets.rs` |
| `crates/kubiq-host/src/data/session.rs` |
| `crates/kubiq-host/src/data/store.rs` |
| `crates/kubiq-host/src/data/tests.rs` |
| `crates/kubiq-host/src/db/kept.rs` |
| `crates/kubiq-host/src/db/tests.rs` |
| `crates/kubiq-host/src/digest.rs` |
| `crates/kubiq-host/src/discovery/draft.rs` |
| `crates/kubiq-host/src/discovery/mod.rs` |
| `crates/kubiq-host/src/discovery/section.rs` |
| `crates/kubiq-host/src/drone/mod.rs` |
| `crates/kubiq-host/src/exec/env.rs` |
| `crates/kubiq-host/src/exec/user.rs` |
| `crates/kubiq-host/src/figures/store.rs` |
| `crates/kubiq-host/src/files/browse.rs` |
| `crates/kubiq-host/src/files/path.rs` |
| `crates/kubiq-host/src/files/related.rs` |
| `crates/kubiq-host/src/gc.rs` |
| `crates/kubiq-host/src/git/release.rs` |
| `crates/kubiq-host/src/health.rs` |
| `crates/kubiq-host/src/help/archive.rs` |
| `crates/kubiq-host/src/help/mod.rs` |
| `crates/kubiq-host/src/host_meta.rs` |
| `crates/kubiq-host/src/host_path.rs` |
| `crates/kubiq-host/src/mcp/agents.rs` |
| `crates/kubiq-host/src/mcp/archify.rs` |
| `crates/kubiq-host/src/mcp/cli.rs` |
| `crates/kubiq-host/src/mcp/cross.rs` |
| `crates/kubiq-host/src/mcp/discovery.rs` |
| `crates/kubiq-host/src/mcp/projects.rs` |
| `crates/kubiq-host/src/mcp/sql/blobs.rs` |
| `crates/kubiq-host/src/mcp/sql/encode.rs` |
| `crates/kubiq-host/src/mcp/sql/mod.rs` |
| `crates/kubiq-host/src/mcp/store/tests.rs` |
| `crates/kubiq-host/src/nav/files.rs` |
| `crates/kubiq-host/src/notebook/server_none.rs` |
| `crates/kubiq-host/src/notebook/tests.rs` |
| `crates/kubiq-host/src/notebook/zmtp.rs` |
| `crates/kubiq-host/src/plan/lineage.rs` |
| `crates/kubiq-host/src/plan/lines.rs` |
| `crates/kubiq-host/src/plan/provenance.rs` |
| `crates/kubiq-host/src/pty/stop/tests.rs` |
| `crates/kubiq-host/src/reply.rs` |
| `crates/kubiq-host/src/runners/just.rs` |
| `crates/kubiq-host/src/runners/make.rs` |
| `crates/kubiq-host/src/runners/mise.rs` |
| `crates/kubiq-host/src/runners/npm.rs` |
| `crates/kubiq-host/src/search/ceiling.rs` |
| `crates/kubiq-host/src/search/fallback.rs` |
| `crates/kubiq-host/src/search/mod.rs` |
| `crates/kubiq-host/src/store/browser_history.rs` |
| `crates/kubiq-host/src/tasksrc/scenario.rs` |
| `crates/kubiq-host/src/tests/run.rs` |
| `crates/kubiq-host/src/tests/store.rs` |
| `crates/kubiq-host/src/tests/unit.rs` |
| `crates/kubiq-host/src/web_assets/manifest_canvas.rs` |
| `crates/kubiq-host/src/web_assets/manifest_drawio.rs` |
| `crates/kubiq-host/src/web_assets/manifest_plotly.rs` |
| `crates/kubiq-host/src/work/mock.rs` |
| `crates/kubiq-proto/src/acp.rs` |
| `crates/kubiq-proto/src/discovery.rs` |
| `crates/kubiq-proto/src/help.rs` |
| `crates/kubiq-proto/src/history.rs` |
| `crates/kubiq-proto/src/merge.rs` |
| `crates/kubiq-proto/src/search.rs` |
| `crates/kubiq-proto/src/store.rs` |
| `crates/kubiq/src/app/api/settings.rs` |
| `crates/kubiq/src/app/api/tab.rs` |
| `crates/kubiq/src/app/api/widgets.rs` |
| `crates/kubiq/src/app/code_nav.rs` |
| `crates/kubiq/src/app/db/activity.rs` |
| `crates/kubiq/src/app/db/analyzer.rs` |
| `crates/kubiq/src/app/db/pg_settings.rs` |
| `crates/kubiq/src/app/db/tablespaces.rs` |
| `crates/kubiq/src/app/discovery.rs` |
| `crates/kubiq/src/app/drone_modes.rs` |
| `crates/kubiq/src/app/exec.rs` |
| `crates/kubiq/src/app/host_secrets.rs` |
| `crates/kubiq/src/app/items_dialogs.rs` |
| `crates/kubiq/src/app/items_edit.rs` |
| `crates/kubiq/src/app/remote_hosts.rs` |
| `crates/kubiq/src/app/remote_tools.rs` |
| `crates/kubiq/src/app/tests.rs` |
| `crates/kubiq/src/app/themes.rs` |
| `crates/kubiq/src/ext/drone.rs` |
| `crates/kubiq/src/ext/message.rs` |
| `crates/kubiq/src/ext/remote.rs` |
| `crates/kubiq/src/ext/titlebar.rs` |
| `crates/kubiq/src/state/a2ui/svg/cost.rs` |
| `crates/kubiq/src/state/api/body.rs` |
| `crates/kubiq/src/state/api/json.rs` |
| `crates/kubiq/src/state/api/tab.rs` |
| `crates/kubiq/src/state/api/widgets.rs` |
| `crates/kubiq/src/state/archify/animate.rs` |
| `crates/kubiq/src/state/archify/compiled.rs` |
| `crates/kubiq/src/state/archify/focus.rs` |
| `crates/kubiq/src/state/archify/mod.rs` |
| `crates/kubiq/src/state/archify/motion.rs` |
| `crates/kubiq/src/state/cells.rs` |
| `crates/kubiq/src/state/db/activity.rs` |
| `crates/kubiq/src/state/db/analyzer.rs` |
| `crates/kubiq/src/state/db/analyzer/raw_text.rs` |
| `crates/kubiq/src/state/db/analyzer/showplan_tests.rs` |
| `crates/kubiq/src/state/db/pg_settings.rs` |
| `crates/kubiq/src/state/db/tablespaces.rs` |
| `crates/kubiq/src/state/discovery.rs` |
| `crates/kubiq/src/state/drone.rs` |
| `crates/kubiq/src/state/exec.rs` |
| `crates/kubiq/src/state/explorer/filter.rs` |
| `crates/kubiq/src/state/explorer/keys.rs` |
| `crates/kubiq/src/state/format.rs` |
| `crates/kubiq/src/state/html_engine/tests.rs` |
| `crates/kubiq/src/state/items_edit.rs` |
| `crates/kubiq/src/state/items_rows.rs` |
| `crates/kubiq/src/state/references.rs` |
| `crates/kubiq/src/state/remote_hosts.rs` |
| `crates/kubiq/src/state/search.rs` |
| `crates/kubiq/src/state/store/form.rs` |
| `crates/kubiq/src/state/teamsim/bench.rs` |
| `crates/kubiq/src/state/tests.rs` |
| `crates/kubiq/src/ui/agent_definitions.rs` |
| `crates/kubiq/src/ui/api/dialogs.rs` |
| `crates/kubiq/src/ui/api/environment.rs` |
| `crates/kubiq/src/ui/api/explorer.rs` |
| `crates/kubiq/src/ui/api/parts.rs` |
| `crates/kubiq/src/ui/api/request.rs` |
| `crates/kubiq/src/ui/api/response.rs` |
| `crates/kubiq/src/ui/api/settings.rs` |
| `crates/kubiq/src/ui/api/tab.rs` |
| `crates/kubiq/src/ui/api/tables.rs` |
| `crates/kubiq/src/ui/archify/agent.rs` |
| `crates/kubiq/src/ui/archify/finder.rs` |
| `crates/kubiq/src/ui/archify/lens.rs` |
| `crates/kubiq/src/ui/archify/mod.rs` |
| `crates/kubiq/src/ui/archify/paint.rs` |
| `crates/kubiq/src/ui/archify/panels.rs` |
| `crates/kubiq/src/ui/archify/settings.rs` |
| `crates/kubiq/src/ui/archify/theme.rs` |
| `crates/kubiq/src/ui/archify/viewer.rs` |
| `crates/kubiq/src/ui/browser_settings.rs` |
| `crates/kubiq/src/ui/cells/agent.rs` |
| `crates/kubiq/src/ui/cells/output.rs` |
| `crates/kubiq/src/ui/code_nav.rs` |
| `crates/kubiq/src/ui/db/activity.rs` |
| `crates/kubiq/src/ui/db/cell_input.rs` |
| `crates/kubiq/src/ui/db/grid.rs` |
| `crates/kubiq/src/ui/db/json.rs` |
| `crates/kubiq/src/ui/db/keys.rs` |
| `crates/kubiq/src/ui/db/pg_settings.rs` |
| `crates/kubiq/src/ui/db/plan.rs` |
| `crates/kubiq/src/ui/db/plan_doc.rs` |
| `crates/kubiq/src/ui/db/results.rs` |
| `crates/kubiq/src/ui/db/tablespaces.rs` |
| `crates/kubiq/src/ui/discovery.rs` |
| `crates/kubiq/src/ui/drone_modes.rs` |
| `crates/kubiq/src/ui/exec.rs` |
| `crates/kubiq/src/ui/items/board.rs` |
| `crates/kubiq/src/ui/items/body.rs` |
| `crates/kubiq/src/ui/items/browser.rs` |
| `crates/kubiq/src/ui/items/compare.rs` |
| `crates/kubiq/src/ui/items/list.rs` |
| `crates/kubiq/src/ui/items/parts.rs` |
| `crates/kubiq/src/ui/items/properties.rs` |
| `crates/kubiq/src/ui/items/toolbar.rs` |
| `crates/kubiq/src/ui/kit/icons.rs` |
| `crates/kubiq/src/ui/kit/panel.rs` |
| `crates/kubiq/src/ui/kit/quota.rs` |
| `crates/kubiq/src/ui/kit/scroll.rs` |
| `crates/kubiq/src/ui/kit/slider.rs` |
| `crates/kubiq/src/ui/mdview/events.rs` |
| `crates/kubiq/src/ui/mdview/fences.rs` |
| `crates/kubiq/src/ui/mdview/highlight.rs` |
| `crates/kubiq/src/ui/mdview/inline.rs` |
| `crates/kubiq/src/ui/mdview/mod.rs` |
| `crates/kubiq/src/ui/mdview/structure.rs` |
| `crates/kubiq/src/ui/mdview/sync.rs` |
| `crates/kubiq/src/ui/notebook/body.rs` |
| `crates/kubiq/src/ui/notebook/cell.rs` |
| `crates/kubiq/src/ui/notebook/find.rs` |
| `crates/kubiq/src/ui/notebook/menu.rs` |
| `crates/kubiq/src/ui/notebook/minimap.rs` |
| `crates/kubiq/src/ui/notebook/navigator.rs` |
| `crates/kubiq/src/ui/providers/dialogs.rs` |
| `crates/kubiq/src/ui/providers/mod.rs` |
| `crates/kubiq/src/ui/pulls/files.rs` |
| `crates/kubiq/src/ui/pulls/list.rs` |
| `crates/kubiq/src/ui/pulls/overview.rs` |
| `crates/kubiq/src/ui/pulls/threads.rs` |
| `crates/kubiq/src/ui/references.rs` |
| `crates/kubiq/src/ui/runbook/settings.rs` |
| `crates/kubiq/src/ui/sink/messages.rs` |
| `crates/kubiq/src/ui/spaces/agent.rs` |
| `crates/kubiq/src/ui/spaces/canvas/draw.rs` |
| `crates/kubiq/src/ui/spaces/canvas/edges.rs` |
| `crates/kubiq/src/ui/spaces/canvas/mod.rs` |
| `crates/kubiq/src/ui/spaces/canvas/node.rs` |
| `crates/kubiq/src/ui/spaces/checks.rs` |
| `crates/kubiq/src/ui/spaces/dev.rs` |
| `crates/kubiq/src/ui/spaces/element.rs` |
| `crates/kubiq/src/ui/spaces/front.rs` |
| `crates/kubiq/src/ui/spaces/html.rs` |
| `crates/kubiq/src/ui/spaces/kit/cards.rs` |
| `crates/kubiq/src/ui/spaces/kit/diff.rs` |
| `crates/kubiq/src/ui/spaces/kit/meter.rs` |
| `crates/kubiq/src/ui/spaces/kit/mod.rs` |
| `crates/kubiq/src/ui/spaces/kit/parts.rs` |
| `crates/kubiq/src/ui/spaces/kit/steps.rs` |
| `crates/kubiq/src/ui/spaces/kit/tests.rs` |
| `crates/kubiq/src/ui/spaces/kit/timeline.rs` |
| `crates/kubiq/src/ui/spaces/library.rs` |
| `crates/kubiq/src/ui/spaces/limits.rs` |
| `crates/kubiq/src/ui/spaces/metrics.rs` |
| `crates/kubiq/src/ui/spaces/mod.rs` |
| `crates/kubiq/src/ui/spaces/overlay.rs` |
| `crates/kubiq/src/ui/spaces/panels.rs` |
| `crates/kubiq/src/ui/spaces/results.rs` |
| `crates/kubiq/src/ui/spaces/running.rs` |
| `crates/kubiq/src/ui/spaces/shell.rs` |
| `crates/kubiq/src/ui/spaces/stats.rs` |
| `crates/kubiq/src/ui/spaces/tone.rs` |
| `crates/kubiq/src/ui/spaces/tsx.rs` |
| `crates/kubiq/src/ui/store/conn_form.rs` |
| `crates/kubiq/src/ui/store/explorer.rs` |
| `crates/kubiq/src/ui/store/listing.rs` |
| `crates/kubiq/src/ui/store/settings.rs` |
| `crates/kubiq/src/ui/themes.rs` |
| `crates/kubiq/src/web_export/canvas_tests.rs` |

<!-- generated:end anchors -->

## Related docs

- [`project-structure.md`](./project-structure.md) — what belongs in each folder, and what never does
- [`architecture.md`](./architecture.md) — why the modules divide this way
- `_docs/_meta/authoring.md` — the duty the anchor table exists to serve
