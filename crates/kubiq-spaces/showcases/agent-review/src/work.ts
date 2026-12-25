// What the agents of the simulation do: their plans, their words and their changes. Plain data.

export interface FileChange { path: string; diff: string }
/** One moment of the work. `step` is the index in the plan. */
export interface Beat { step: number; activity: "thinking" | "writing" | "tools" | "needs-you"; title: string; text?: string; icon: string; mono?: boolean; ask?: Ask }
export interface Ask { title: string; text: string; allow: string; deny: string }
export interface Job {
  id: string; name: string; harness: string; model: string; branch: string;
  task: { code: string; title: string; priority: "low" | "normal" | "high"; labels: string[] };
  plan: string[]; beats: Beat[]; files: FileChange[]; summary: string; checks: string;
  /** How many beats are done when the desk opens. */
  done: number; context: number; tokens: { cached: number; input: number; output: number }; cost: number; budget: number;
}

const beat = (step: number, activity: Beat["activity"], icon: string, title: string, text?: string, mono?: boolean): Beat =>
  ({ step, activity, icon, title, text, mono });

const head = (path: string, a: string, b: string) => `diff --git a/${path} b/${path}\nindex ${a}..${b} 100644\n--- a/${path}\n+++ b/${path}\n`;
const fresh = (path: string, b: string) => `diff --git a/${path} b/${path}\nnew file mode 100644\nindex 0000000..${b}\n--- /dev/null\n+++ b/${path}\n`;

export const JOBS: Job[] = [
  {
    id: "ada", name: "Ada", harness: "claude-code", model: "opus", branch: "fix/reaper-lock",
    task: { code: "T-118", title: "A slow child must not block the reaper", priority: "high", labels: ["host", "bug"] },
    plan: ["Reproduce the stall", "Move the wait off the lock", "Add a test with a slow child", "Run the host tests", "Update the document"],
    summary: "The reaper waited for a child while it held the table lock. One slow child then stopped every pane. The wait now runs on the pool.",
    checks: "214 tests passed, clippy clean",
    beats: [
      beat(0, "tools", "file-search", "Read reaper.rs and 3 more files"),
      beat(0, "tools", "terminal", "cargo test -p host slow_child", "1 failed: timed out after 5 s", true),
      beat(1, "thinking", "lightbulb", "The lock is held across wait()"),
      beat(1, "writing", "pencil", "Changed reaper.rs", "The child leaves the table before the wait"),
      beat(2, "writing", "file-plus", "Added tests/slow_child.rs"),
      beat(3, "tools", "terminal", "cargo test -p host", "214 passed", true),
      beat(4, "writing", "file-text", "Updated host.md"),
    ],
    done: 7, context: 46, tokens: { cached: 812, input: 64, output: 21 }, cost: 1.84, budget: 4,
    files: [
      {
        path: "crates/host/src/reaper.rs", diff: `${head("crates/host/src/reaper.rs", "3b1f0c2", "9ad27e1")}@@ -18,14 +18,20 @@ pub struct Reaper {
 impl Reaper {
     /// Take the exit code of a child that ended.
     pub fn reap(&self, pane: PaneId) {
-        let mut table = self.children.lock();
-        if let Some(child) = table.get_mut(&pane) {
-            let status = child.wait();
-            self.report(pane, status);
-            table.remove(&pane);
-        }
+        // The child leaves the table first, so the wait never holds the lock.
+        let Some(mut child) = self.children.lock().remove(&pane) else {
+            return;
+        };
+        let report = self.report.clone();
+        self.pool.spawn(move || {
+            let status = child.wait();
+            report.send(Exit { pane, status }).ok();
+        });
     }
 
     pub fn len(&self) -> usize {
         self.children.lock().len()
     }
@@ -61,7 +67,7 @@ impl Drop for Reaper {
     fn drop(&mut self) {
-        for (_, child) in self.children.lock().iter_mut() {
+        for (_, mut child) in self.children.lock().drain() {
             child.kill().ok();
         }
     }
 }
`,
      },
      {
        path: "crates/host/tests/slow_child.rs", diff: `${fresh("crates/host/tests/slow_child.rs", "51c0aa7")}@@ -0,0 +1,17 @@
+//! A child that ends late must not stop the others.
+
+use std::time::{Duration, Instant};
+
+use host::testing::{fast_child, slow_child, Rig};
+
+#[test]
+fn a_slow_child_does_not_hold_the_table() {
+    let rig = Rig::new();
+    rig.start(slow_child(Duration::from_secs(5)));
+    let quick = rig.start(fast_child());
+
+    let start = Instant::now();
+    rig.wait_for_exit(quick);
+
+    assert!(start.elapsed() < Duration::from_millis(500));
+}
`,
      },
      {
        path: "docs/host.md", diff: `${head("docs/host.md", "77e2b10", "c02f9d4")}@@ -40,6 +40,7 @@ ## The end of a child
 The reaper takes the exit code of each child.
-It waits in place.
+It takes the child out of its table and waits on the pool.
+So a child that ends late does not stop the others.
 
 The exit goes to the coordinator as one message.
`,
      },
    ],
  },
  {
    id: "bo", name: "Bo", harness: "codex", model: "gpt-codex", branch: "feat/branch-in-tab",
    task: { code: "T-121", title: "Show the branch in the tab of a pane", priority: "normal", labels: ["ui"] },
    plan: ["Find where the tab is drawn", "Carry the branch in the pane facts", "Draw it after the title", "Check the pictures"],
    summary: "The tab shows the branch in a muted tone after the title. A branch longer than 24 characters loses its middle.",
    checks: "88 tests passed, 4 pictures changed",
    beats: [
      beat(0, "tools", "search", "Searched for \"fn tab_title\"", "3 places"),
      beat(1, "writing", "pencil", "Changed facts.rs"),
      beat(1, "tools", "terminal", "cargo check -p ui", "0 errors", true),
      beat(2, "writing", "pencil", "Changed tab.rs"),
      beat(2, "thinking", "lightbulb", "A long branch pushes the close button out"),
      beat(2, "writing", "pencil", "Cut the middle of a long branch"),
      beat(3, "tools", "image", "Made 4 pictures", "Dark and light, wide and narrow"),
      beat(3, "thinking", "eye", "Looked at the pictures", "No text is cut without a sign"),
    ],
    done: 3, context: 28, tokens: { cached: 301, input: 42, output: 12 }, cost: 0.71, budget: 3,
    files: [
      {
        path: "crates/ui/src/tab.rs", diff: `${head("crates/ui/src/tab.rs", "a71be44", "e0d9c36")}@@ -52,8 +52,13 @@ fn tab(pane: &Pane, focused: bool) -> impl IntoElement {
     row()
         .gap_1()
         .child(icon(pane.kind))
-        .child(label(&pane.title))
+        .child(label(&pane.title).flex_shrink())
+        .when_some(pane.facts.branch.as_ref(), |row, branch| {
+            row.child(
+                label(&cut_middle(branch, 24)).tone(Tone::Muted),
+            )
+        })
         .child(close_button(pane.id))
 }
`,
      },
      {
        path: "crates/ui/src/facts.rs", diff: `${head("crates/ui/src/facts.rs", "19f0d2c", "4be7710")}@@ -9,6 +9,8 @@ pub struct Facts {
     pub folder: String,
     pub harness: Option<Harness>,
+    /// The branch of the folder. None outside a repository.
+    pub branch: Option<String>,
 }
`,
      },
    ],
  },
  {
    id: "cy", name: "Cy", harness: "gemini", model: "gemini-pro", branch: "chore/deps-january",
    task: { code: "T-109", title: "Move to the January dependencies", priority: "normal", labels: ["build"] },
    plan: ["List what is old", "Update the lock file", "Fix what broke", "Run all tests"],
    summary: "17 packages move up. tokio-util needed one change, because a name moved.",
    checks: "641 tests passed",
    beats: [
      beat(0, "tools", "terminal", "cargo outdated", "17 packages", true),
      { ...beat(1, "needs-you", "hand", "Asked to run cargo update"), ask: { title: "Cy wants to run cargo update", text: "It reads the package index over the network and changes Cargo.lock. Nothing else in the project changes.", allow: "Allow once", deny: "Deny" } },
      beat(1, "tools", "terminal", "cargo update", "17 updated, 2 added, 1 removed", true),
      beat(2, "writing", "pencil", "Changed codec.rs", "The name moved in tokio-util"),
      beat(3, "tools", "terminal", "cargo test --workspace", "641 passed", true),
    ],
    done: 2, context: 12, tokens: { cached: 96, input: 18, output: 3 }, cost: 0.14, budget: 2,
    files: [
      {
        path: "Cargo.toml", diff: `${head("Cargo.toml", "0aa41f9", "d3310be")}@@ -31,8 +31,8 @@ [workspace.dependencies]
 anyhow = "1"
-tokio = { version = "1.48", features = ["full"] }
-tokio-util = "0.7"
+tokio = { version = "1.49", features = ["full"] }
+tokio-util = "0.8"
 serde = { version = "1", features = ["derive"] }
`,
      },
      {
        path: "crates/proto/src/codec.rs", diff: `${head("crates/proto/src/codec.rs", "be20c18", "6f4a1d5")}@@ -1,6 +1,6 @@
 use bytes::BytesMut;
-use tokio_util::codec::length_delimited::LengthDelimitedCodec;
+use tokio_util::codec::LengthDelimitedCodec;
 
 /// Frames of at most 16 MiB.
 pub fn codec() -> LengthDelimitedCodec {
`,
      },
    ],
  },
  {
    id: "di", name: "Di", harness: "opencode", model: "sonnet", branch: "perf/index-batches",
    task: { code: "T-097", title: "Index a large project in half the time", priority: "high", labels: ["host", "performance"] },
    plan: ["Measure today", "Write in batches", "Measure again", "Test a stop in the middle", "Write down the numbers"],
    summary: "The index writes 500 files in one transaction. 48 000 files take 9.1 s and took 21.4 s before.",
    checks: "214 tests passed, bench 2.35 times faster",
    beats: [
      beat(0, "tools", "gauge", "Benched 48 000 files", "21.4 s"),
      beat(1, "thinking", "lightbulb", "Each file is a transaction of its own"),
      beat(1, "writing", "pencil", "Changed index.rs", "500 files in one transaction"),
      beat(2, "tools", "gauge", "Benched 48 000 files", "9.1 s"),
      beat(3, "writing", "file-plus", "Added a test that stops in a batch"),
      beat(3, "tools", "terminal", "cargo test -p host index", "31 passed", true),
      beat(4, "writing", "file-text", "Updated index.md"),
    ],
    done: 4, context: 63, tokens: { cached: 1240, input: 118, output: 34 }, cost: 2.96, budget: 5,
    files: [
      {
        path: "crates/host/src/index.rs", diff: `${head("crates/host/src/index.rs", "c81d7f3", "20be9a6")}@@ -88,12 +88,20 @@ impl Index {
     pub fn add_all(&mut self, files: impl Iterator<Item = File>) -> Result<usize> {
         let mut count = 0;
-        for file in files {
+        // One transaction for each file spent most of the time in fsync.
+        for batch in &files.chunks(BATCH) {
             let tx = self.db.transaction()?;
-            insert(&tx, &file)?;
+            for file in batch {
+                insert(&tx, &file)?;
+                count += 1;
+            }
             tx.commit()?;
-            count += 1;
+            if self.stop.is_set() {
+                break;
+            }
         }
         Ok(count)
     }
`,
      },
    ],
  },
  {
    id: "ed", name: "Ed", harness: "copilot", model: "gpt-mini", branch: "docs/first-run",
    task: { code: "T-124", title: "Write the page about the first start", priority: "low", labels: ["docs"] },
    plan: ["Read the first-run code", "Write the page", "Add it to the index"],
    summary: "A page about the first start, with the choice of a project and of the agents.",
    checks: "Document lint clean",
    beats: [
      beat(0, "tools", "file-search", "Read first_run.rs"),
      beat(1, "writing", "file-plus", "Added first-run.md"),
      beat(1, "thinking", "eye", "Compared each sentence with the code"),
      beat(2, "writing", "pencil", "Changed INDEX.md"),
    ],
    done: 1, context: 9, tokens: { cached: 40, input: 11, output: 2 }, cost: 0.05, budget: 1,
    files: [
      {
        path: "docs/first-run.md", diff: `${fresh("docs/first-run.md", "aa09e12")}@@ -0,0 +1,9 @@
+# The first start
+
+Kubiq opens with no project. Choose a folder, or drop one on the window.
+
+Then choose an agent. The list holds the programs that Kubiq finds on this machine.
+A program that is not signed in has a mark, and one press opens its sign-in.
+
+Nothing is sent before you write to an agent.
+
`,
      },
    ],
  },
];
