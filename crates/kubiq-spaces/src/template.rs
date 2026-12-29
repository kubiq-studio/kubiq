//! The files of a new space. `spaces-cli new` and the workshop write the same ones.

use crate::api;

pub const TEMPLATES: [&str; 4] = ["a2ui", "canvas", "html", "nsh"];

const TEMPLATE_A2UI: &str = r#"import { ui, layout, state, commands, bind } from "kubiq";
import { Column, Row, Text, Button, TextField, Panel } from "kubiq/a2ui";

const main = ui.a2ui("main", { name: "world", clicks: state.get("clicks", 0) });

main.render(() => (
  <Panel title="Hello" icon="sparkles">
    <Column>
      <Text text={`Hello, ${main.model.name}.`} variant="h2" />
      <TextField label="Name" value={bind("/name")} />
      <Row>
        <Button label="Click" variant="primary" onClick={() => {
          main.set("/clicks", main.model.clicks + 1);
          state.set("clicks", main.model.clicks);
        }} />
        <Text text={`${main.model.clicks} clicks`} tone="muted" />
      </Row>
    </Column>
  </Panel>
));

layout.set({ centre: main });
commands.add({ id: "reset", title: "Reset the counter", run: () => main.set("/clicks", 0) });
"#;

const TEMPLATE_CANVAS: &str = r#"import { ui, layout } from "kubiq";

const board = ui.canvas("board", { snap: 8, connect: true });

board.group({ id: "todo", title: "To do", layout: "column", x: 0, y: 0, w: 240 });
board.group({ id: "done", title: "Done", layout: "column", x: 280, y: 0, w: 240, tone: "success" });
board.node({ id: "a", title: "Write the space", group: "todo" });
board.node({ id: "b", title: "Run it", subtitle: "spaces-cli run .", group: "todo" });

board.on("move", (e) => {
  for (const n of e.nodes) board.node({ id: n.id, tone: n.group === "done" ? "success" : "default" });
});
board.on("connect", (e) => {
  board.edge({ id: `${e.from}-${e.to}`, from: e.from, to: e.to });
});
board.on("ground", (e) => {
  if (e.double) board.node({ id: crypto.randomUUID(), title: "New", x: e.x, y: e.y });
});

layout.set({ centre: board });
"#;

const TEMPLATE_HTML: &str = r#"import { ui, layout } from "kubiq";

const page = ui.html("page", "web/index.html", { data: { title: "Hello from the script" } });
let count = 0;

page.on("clicked", () => {
  count += 1;
  page.emit("count", count);
});
page.expose("double", (n: number) => n * 2);

layout.set({ centre: page });
"#;

const TEMPLATE_PAGE: &str = r#"<!doctype html>
<meta charset="utf-8">
<title>Page</title>
<h1 id="title"></h1>
<button id="go" class="primary">Click</button> <span id="count">0</span>
<script type="module" src="page.js"></script>
"#;

const TEMPLATE_PAGE_JS: &str = r#"/// <reference path="page.d.ts" />
// `window.space` is the bridge to the script. The page has no other power.
// The policy of a page refuses script that is inside the HTML.
document.getElementById("title").textContent = space.data.title;
document.getElementById("go").onclick = () => space.emit("clicked");
space.on("count", (n) => { document.getElementById("count").textContent = n; });
"#;

const TEMPLATE_NSH: &str = r#"import { ui, layout } from "kubiq";
import { Text } from "kubiq/a2ui";

let count = 0;
try {
  const view = ui.nsh("main", "ui/App.tsx", { data: { title: "Hello from the script" } });
  view.expose("add", (by: number) => (count += by));
  layout.set({ centre: view });
} catch (error) {
  // The user can refuse the permission, and a view can have an error.
  const form = ui.a2ui("main");
  form.render(() => <Text text={String(error)} tone="muted" />);
  layout.set({ centre: form });
}
"#;

const TEMPLATE_VIEW: &str = r#"/// <reference path="view.d.ts" />
// A view has no `kubiq` API. It speaks to the script with `space`.
// The controls of `kubiq/nsh/kit` have the look of Kubiq.
import { mount, signal, Text } from "nsh";
import { space } from "kubiq/nsh";
import { Button, Card, Panel } from "kubiq/nsh/kit";

function App() {
  const count = signal(0);
  const add = async () => count.set(await space.call<number>("add", 1));
  return (
    <Panel class="gap-3 p-4">
      <Text class="text-lg">{space.data.title}</Text>
      <Card tone="accent" class="p-3">
        <Text class="text-muted-foreground">{count()} clicks</Text>
      </Card>
      <Button variant="primary" onPress={add} class="self-start">Click</Button>
    </Panel>
  );
}

mount(App);
"#;

const TSCONFIG: &str = r#"{
  "compilerOptions": {
    "target": "ES2022",
    "module": "ESNext",
    "moduleResolution": "Bundler",
    "lib": ["ES2023"],
    "strict": true,
    "noEmit": true,
    "skipLibCheck": true,
    "resolveJsonModule": true,
    "allowImportingTsExtensions": true,
    "jsx": "react-jsx",
    "jsxImportSource": "kubiq",
    "types": []
  },
  "include": ["src", "types"]
}
"#;

/// Lower-case letters, digits and single dashes: a part of an id, and the name of a folder.
pub fn slug(name: &str) -> String {
    let mut out = String::new();
    for c in name.to_lowercase().chars() {
        match c.is_ascii_alphanumeric() {
            true => out.push(c),
            false if !out.is_empty() && !out.ends_with('-') => out.push('-'),
            false => {}
        }
    }
    let out = out.trim_end_matches('-');
    if out.is_empty() { "space" } else { out }.to_string()
}

/// A text as a TOML string, with its quotes.
pub fn quoted(text: &str) -> String {
    toml::Value::String(text.to_string()).to_string()
}

/// The files of a new space by their path. `template` is one of [`TEMPLATES`].
pub fn files(template: &str, id: &str, name: &str) -> Result<Vec<(&'static str, String)>, String> {
    if crate::manifest::reserved(name) {
        return Err(crate::manifest::RESERVED.into());
    }
    let (entry, source) = match template {
        "a2ui" => ("src/main.tsx", TEMPLATE_A2UI),
        "canvas" => ("src/main.ts", TEMPLATE_CANVAS),
        "html" => ("src/main.ts", TEMPLATE_HTML),
        "nsh" => ("src/main.tsx", TEMPLATE_NSH),
        other => {
            return Err(format!(
                "no template `{other}`. The templates are a2ui, canvas, html and nsh."
            ));
        }
    };
    let line = api::newest(api::lines());
    let types = |name: &str| line.types.iter().find(|(n, _)| *n == name).unwrap().1;
    let (requires, ui) = match template {
        "nsh" => ("requires = [\"gpui-fast\"]\n", "[ui]\nnsh = true\n\n"),
        _ => ("", ""),
    };
    let manifest = format!(
        "manifest = 1\n\n[space]\nid = {}\nname = {}\nversion = \"0.1.0\"\napi = \"{}\"\nentry = \"{entry}\"\ndescription = \"\"\n{requires}\n# A space has no power without an entry here. The manifest editor and `space.schema.json` have the keys.\n# [permissions.http]\n# hosts = [\"api.example.com\"]\n\n{ui}[limits]\nmemory_mb = 64\nstep_ms = 2000\n",
        quoted(id),
        quoted(name),
        line.short()
    );
    let mut files = vec![
        ("space.toml", manifest),
        (entry, source.to_string()),
        ("tsconfig.json", TSCONFIG.to_string()),
        ("types/kubiq.d.ts", types("kubiq.d.ts").to_string()),
        ("types/a2ui.d.ts", types("a2ui.d.ts").to_string()),
    ];
    let shown = match template {
        "a2ui" => {
            r#"[ {"expect": {"text": "Hello, world."}}, {"click": "Click"}, {"expect": {"text": "1 clicks"}} ]"#
        }
        "canvas" => r#"[ {"expect": {"surface": "board", "text": "Write the space"}} ]"#,
        "nsh" => r#"[ {"expect": {"surface": "main"}} ]"#,
        _ => r#"[ {"expect": {"surface": "page"}} ]"#,
    };
    files.push((
        "tests/start.json",
        format!("{{\n  \"name\": \"Starts\",\n  \"steps\": {shown}\n}}\n"),
    ));
    if template == "html" {
        files.push(("web/index.html", TEMPLATE_PAGE.to_string()));
        files.push(("web/page.js", TEMPLATE_PAGE_JS.to_string()));
        files.push(("web/page.d.ts", types("page.d.ts").to_string()));
    }
    if template == "nsh" {
        files.push(("ui/App.tsx", TEMPLATE_VIEW.to_string()));
        files.push(("ui/view.d.ts", types("view.d.ts").to_string()));
    }
    Ok(files)
}
