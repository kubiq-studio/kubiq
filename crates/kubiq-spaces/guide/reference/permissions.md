# Permissions and the safe mode

A space starts with no power. It draws, computes, keeps `state`, and reads and writes its own files
under `$data`. Everything else is asked for in `space.toml`, shown to the user on a card, and checked
again on each call.

| Power | Manifest | Call |
|---|---|---|
| Own files, always granted | none | `fs.read("$bundle/assets/x.json")`, `fs.write("$data/x.json", text)` |
| Other files | `[[permissions.fs]]` with `root` and `write` | `fs.read("$project/docs/a.md")` |
| Network of the script | `[permissions.http]` with `hosts` | `http.fetch(url)` |
| Network of a page | `[web]` with `connect` and `resource` | `fetch(url)` in the page |
| A view in TSX inside Kubiq, `ui:nsh` | `[ui]` with `nsh = true`, from `api = "0.7"` | `ui.nsh(id, file)`: [nsh.md](nsh.md). Medium risk. The view itself has no power |
| A page in the browser of the system | `[web]` with `live = true`, from `api = "0.3"` | `ui.html(id, page, { render: "live" })`: [html.md](html.md) |
| The graphics card for a page, `web:webgl` | `[web]` with `webgl = true`, from `api = "0.9"` | `canvas.getContext("webgl2")` in the page: [html.md](html.md#webgl) |
| A program that answers once | `[[permissions.proc]]`, one row for each use | `proc.exec("name", args)` |
| A program that runs on | The same row with `stream = true` | `proc.spawn("name", args)` |
| Projects, tasks and agents of Kubiq | `[permissions.kubiq]`, from `api = "0.2"` | `projects`, `tasks`, `agents`: [kubiq.md](kubiq.md) |
| A connection of the user | `[[permissions.connections]]`, from `api = "0.5"` | `connections`: [below](#connections) |
| A key that Kubiq keeps | `[[permissions.secrets]]`, from `api = "0.5"` | `secrets`: [below](#secrets) |
| Files that the user selects | `[permissions.pick]`, from `api = "0.5"` | `fs.pick`: [below](#files-that-the-user-selects) |
| A line of the shell | `[[permissions.shell]]`, from `api = "0.5"` | `shell`: [program.md](program.md#a-line-of-the-shell) |
| Agents that the space starts | `[permissions.agents]`, from `api = "0.5"` | `agents.start`: [kubiq.md](kubiq.md#agents) |
| The tools of Kubiq | `[[permissions.tools]]`, from `api = "0.5"` | `tools`: [kubiq.md](kubiq.md#tools) |
| A sign-in at a service | `[[permissions.oidc]]`, from `api = "0.6"` | `oidc.authorize`: [below](#sign-in-at-a-service) |
| Functions and events for agents | `[permissions.channel]`, from `api = "0.6"` | `channel`: [kubiq.md](kubiq.md#functions-and-events-for-agents) |
| Files of the project in the editor | none | `editor.link`, `editor.open`: [kubiq.md](kubiq.md#files-in-the-editor) |
| Web pages in the browser of the user | none, in a step of the user | `links.open`, from `api = "0.9"`: [kubiq.md](kubiq.md#web-pages) |
| The clipboard, write only | none, in a step of the user | `ui.clipboard.write(text)` |

## Ask for the least

The card shows what you ask in plain rows. A wide request is refused more often. A row with a high risk
starts at Deny. After an update, each new or changed row starts at Deny too, and the user must allow it.

* Name one folder, not `$home`. Leave `write` out when you only read.
* Name exact hosts.
* Take `tasks = "read"` when you change nothing, and `projects = "current"` when one project is enough.
  With a network row beside it, the card says where the data can go: five places by name, and the number of
  the others.
* Write one `proc` row for each verb, and one expression for each argument.

```toml
[[permissions.proc]]
name = "docker-ps"
program = "docker"
args = ["ps", "--all", "--format", "json"]

[[permissions.proc]]
name = "docker-stop"
program = "docker"
args = ["stop", "[0-9a-f]{12,64}"]
```

Each entry of `args` is a regular expression for one whole argument. `proc` has no shell, so there is
nothing to quote and no pipe. For a pipe, use a [line of the shell](program.md#a-line-of-the-shell).

The program gets `PATH`, `HOME`, `TMPDIR`, the time zone and the language of the user, and no other
variable. Name up to eight more in the row: `env = ["DOCKER_HOST"]`. The card shows them, and a variable
that the user has not set does not arrive. A name is accepted when it leads to a place or a choice: two or
more upper-case words that end in `HOST`, `PORT`, `REGION`, `ZONE`, `CLUSTER`, `CONTEXT`, `PROFILE`,
`NAMESPACE`, `PROJECT`, `ACCOUNT`, `TENANT` or `SUBSCRIPTION`, and also `DOCKER_CERT_PATH`,
`DOCKER_TLS_VERIFY` and `SSH_AUTH_SOCK`. Names of keys, tokens and files, and names that change which code
runs, are refused.

## A program that runs on

`exec` waits for the end and gives the whole output. For `logs --follow` or a build with progress, write
`stream = true` in the row and use `spawn`:

```toml
[[permissions.proc]]
name = "docker-logs"
program = "docker"
args = ["logs", "--follow", "--tail", "200", "[0-9a-f]{64}"]
stream = true                 # the card says that it may run with no time limit
```

```ts check
import { proc } from "kubiq";

export function follow(id: string, show: (texts: string[]) => void): () => void {
  const program = proc.spawn("docker-logs", ["logs", "--follow", "--tail", "200", id]);
  program.onLines((lines, dropped) => {
    show([...(dropped ? [`(${dropped} lines left out)`] : []), ...lines.map((l) => l.text)]);
  });
  program.done.then(({ code, killed }) => { if (!killed) console.log("ended with", code); }, (e) => console.warn(e.code, e.message));
  return program.kill;
}
```

* Lines come in groups, some at a time. Draw once for each group. `l.stream` is `stdout` or `stderr`.
* `done` rejects when the program does not start, with the same codes as `exec`. Always handle it.
* `kill` asks the program to end, and forces it after two seconds. A reload, a close and a crash of the
  space end it at once. Kill the old program before you start one for another item.
* A space runs 8 programs at a time. A line is cut at 16 KiB. When your script does not keep up, the oldest
  lines are left out, and `dropped` counts them.

## The user selects

For a connection, a project, a database, a store, a site, an agent or a file, Kubiq shows a dialog of its
own. The user's choice is the permission for that one instance. The script never sees the ones that were not
selected, and it cannot answer the dialog. An agent that drives the space cannot answer it either.

* A `pick` of the script gives `null`, `[]` or `false` on a cancel. A second `pick` fails while a dialog is open.
* A call that needs an answer opens the dialog by itself. A cancel is then a `PermissionError` with
  `permission` `dialog`.
* A choice holds until the space closes, also after a reload. With **Remember**, Kubiq keeps a connection,
  a project, a database, a store, a site or the setup of an agent, for this code, this project and this ask.
* The user removes a choice with the Permissions button, and the next call is refused.
* After a cancel, the same dialog does not open by itself for 30 seconds. After 3 cancels in a row in one
  minute, each dialog is refused for one minute. Ask from a handler of the user, and never in a loop.
* `ui.confirm` and `ui.prompt` have a count of their own. After 3 cancels in a row in one minute they fail for
  one minute with `denied` and the `permission` `dialog`. Their dialog has the title `Message from <Name>`,
  and only its buttons close it.
* A permission dialog and the card are in front of all that your script shows. A toast, a menu or a dialog of
  the script waits until the user answered. A window shows one permission dialog or card at a time, also with
  two spaces side by side.

## Connections

```toml
[[permissions.connections]]
provider = "github"     # github, gitlab, gitea, azure_devops, atlassian, google, trello, entra
access = "read"         # or "write". The default is "read"
paths = ["/repos/.*", "/projects/group(%2F|/)name"]   # optional
```

```ts check
import { connections } from "kubiq";

export async function repos(): Promise<string[]> {
  // The name of a provider uses the selected connection, or asks the user for one.
  const res = await connections.fetch("github", "/user/repos?per_page=20");
  if (!res.ok) throw new Error(`GitHub answered ${res.status}`);
  return res.json<Array<{ full_name: string }>>().map((r) => r.full_name);
}
```

* `use({ provider })` gives the connection that the user selected last, or asks. `pick` asks each time, and
  `list` gives the selected ones. A cancel of `use` or `fetch` is `denied` with `permission` `dialog`.
* A manifest has one row for each provider.
* With `paths`, one expression must match the whole path, without the query, as you write it and in each
  decoded form. So `/projects/group%2Fname` needs `(%2F|/)`.
* A backtick is an error in an expression. Write `\x60`.
* `sudo` of GitLab is refused.
* `path` starts with `/` and is joined to the address of the API. It cannot leave that origin and base path.
* With `access = "read"` only `GET` and `HEAD` go out. So a GraphQL query needs `write`.
* The host adds the credential. A header such as `authorization` or `cookie` is an error, also `range` and
  `accept-encoding`.
* A redirect that leaves the API is not followed. The answer has the status 3xx, and `location` without the
  query and the fragment.
* An answer is 8 MiB at most.
* A connection that uses the sign-in of a command line tool is refused.
* Some parts of a service are on another address, so they are not reachable: see [limits.md](limits.md).

## Secrets

A space keeps a key that the user types, and sends it with `http.fetch`. It cannot read it back.

```toml
[permissions.http]
hosts = ["api.openai.com"]     # each host of a secret is also here

[[permissions.secrets]]
name = "openai"
hosts = ["api.openai.com"]
label = "OpenAI API key"      # optional. The dialog shows it
# body = true                 # only when the value must go into a body. A High row on the card
```

```ts check
import { secrets, http } from "kubiq";

export async function ask(prompt: string): Promise<string> {
  if (!(await secrets.has("openai")) && !(await secrets.ask("openai", { reason: "To call the model" }))) return "";
  const res = await http.fetch("https://api.openai.com/v1/responses", {
    method: "POST",
    headers: { authorization: `Bearer ${secrets.use("openai")}`, "content-type": "application/json" },
    body: JSON.stringify({ model: "gpt-5", input: prompt }),
  });
  return res.text();
}
```

* `secrets.use(name)` gives a mark. The host puts the value in its place in header values of `http.fetch`. A
  mark in a URL or in the name of a header is an error.
* A mark in a body needs `body = true`. A service can keep a body as a text, and the space could then read
  the value back. In a body with a JSON `content-type`, the mark stands inside a string.
* The host takes each value that went out from every later answer of `http.fetch` and `connections.fetch`,
  until the space closes. An open space sends 32 different values at most.
* The request goes to a host of the secret, over `https` or to an address of this machine that the manifest
  names. Each redirect is checked again.
* A request with a secret cannot have the header `range` or `accept-encoding`.
* `secrets.set(name, value)` keeps a value that the script has. A value is 4 characters to 16 KiB.
* The secrets belong to this code and this id. Another author or another folder has other ones. The user can
  see and remove them with the Permissions button.
* A server can send the value back in a form that the host does not find. Name only hosts that you trust.

## Sign in at a service

`oidc.authorize` signs the user in with OpenID Connect or OAuth 2.0, from `api = "0.6"`. It uses the
authorization code flow with PKCE (S256), in the browser of the system. Your script gets the code and gets
the tokens itself.

```toml
[permissions.http]
hosts = ["login.example.com"]     # the host of the token endpoint

[[permissions.oidc]]
name = "company"
hosts = ["login.example.com"]     # the hosts of the sign-in page
# redirect = "http://localhost:8765/callback"   # for a service that needs the exact address

[[permissions.secrets]]           # only to keep the refresh token
name = "company"
hosts = ["login.example.com"]
body = true                       # the refresh sends it in a body. A High row on the card
```

```ts check
import { oidc, http, secrets } from "kubiq";

const CLIENT_ID = "my-client-id";
const TOKEN_URL = "https://login.example.com/oauth2/token";
const FORM = { "content-type": "application/x-www-form-urlencoded" };

type Tokens = { access_token: string; id_token?: string; refresh_token?: string };

/** The payload of a JWT. The API has no `atob`. */
function claims(token: string): Record<string, unknown> {
  const abc = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
  const bytes: number[] = [];
  let bits = 0;
  let have = 0;
  for (const c of token.split(".")[1] ?? "") {
    bits = ((bits << 6) | abc.indexOf(c)) & 0xffffff;
    have += 6;
    if (have >= 8) {
      have -= 8;
      bytes.push((bits >> have) & 0xff);
    }
  }
  return JSON.parse(new TextDecoder().decode(new Uint8Array(bytes)));
}

async function tokens(body: string): Promise<Tokens> {
  const res = await http.fetch(TOKEN_URL, { method: "POST", headers: FORM, body });
  if (!res.ok) throw new Error(`The token endpoint answered ${res.status}`);
  return res.json<Tokens>();
}

// Encoded, because the mark of `secrets.use` goes into the form as it is.
async function keep(t: Tokens): Promise<string> {
  if (t.refresh_token) await secrets.set("company", encodeURIComponent(t.refresh_token));
  return t.access_token;
}

export async function signIn(): Promise<string> {
  const answer = await oidc.authorize("company", {
    url: "https://login.example.com/oauth2/authorize",
    clientId: CLIENT_ID,
    scope: "openid profile offline_access",
    reason: "To read your tickets",
  });
  const t = await tokens(new URLSearchParams({
    grant_type: "authorization_code",
    code: answer.code,
    redirect_uri: answer.redirectUri,
    client_id: CLIENT_ID,
    code_verifier: answer.codeVerifier,
  }).toString());
  // The ID token came from the token endpoint over https. Its `nonce` ties it to this sign-in.
  if (!t.id_token || claims(t.id_token).nonce !== answer.nonce) throw new Error("The ID token is not of this sign-in.");
  return keep(t);
}

export async function refresh(): Promise<string> {
  if (!(await secrets.has("company"))) return signIn();
  const fixed = new URLSearchParams({ grant_type: "refresh_token", client_id: CLIENT_ID }).toString();
  return keep(await tokens(`${fixed}&refresh_token=${secrets.use("company")}`));
}
```

* Call `signIn` from an action of the user. Kubiq shows a dialog each time, and no yes is remembered. The
  button of the dialog opens the sign-in page.
* Register the redirect address at the service. The default is `http://127.0.0.1/callback`, with a free port
  for each sign-in. A service that needs the exact address takes a fixed port, from 1024, in `redirect`.
  A port that is not free is an error before the dialog.
* `url` is on a host of the row, over `https`. `http` works only for a local address that the row names.
* Kubiq writes `client_id`, `scope`, `response_type`, `redirect_uri`, `state`, `nonce` and the PKCE
  challenge. Do not put them, `request`, `request_uri` or `response_mode` into `url` or `params`.
* The user has 5 minutes at the service, and `timeoutMs` can raise it to 10. After that the code of the error
  is `timeout`.
* A cancel in the dialog is a `PermissionError` with `permission` `dialog`. A no at the service
  (`access_denied`) is one with `oidc`. A newer sign-in of the space ends the one before.
* Exchange the code one time, and soon. The host of the token endpoint is in `[permissions.http]`.
* `form_post` and the implicit flow are not supported.

## Files that the user selects

```toml
[permissions.pick]
read = true       # the default
write = false     # also write what was not selected to save in
```

```ts check
import { fs } from "kubiq";

export async function copyCsv(): Promise<void> {
  const [source] = await fs.pick({ kind: "file", title: "Select a table", extensions: ["csv"] });
  if (!source) return;
  const text = await fs.read(source.path);
  const [target] = await fs.pick({ kind: "save", name: "copy.csv" });
  if (target) await fs.write(target.path, text);
}
```

* `kind` is `file` (the default), `files`, `folder` or `save`. The file can be anywhere on the disk.
* The answer has a `path` such as `$picked/0/data.csv`. It works in each `fs` call until the space closes.
  It is not the path on the disk.
* A file opens that file alone. A folder opens all that is in it.
* `save` gives a path that the space may write. With `write = true` the space may also write the others.
* `fs.readBytes` and `fs.writeBytes` are for files that are not text.
* A file is 16 MiB at most. One selection has 64 files at most, and a space holds 512.

## Handle the three answers

A call can work, fail, or be refused. Draw all three.

The user can change an answer later with the Permissions button at the top right of the space. The space then
starts again. When a refusal stops your space, name that button.

```tsx check
import { ui, proc, PermissionError } from "kubiq";
import { Empty, Button, Text } from "kubiq/a2ui";

type View = { kind: "loading" } | { kind: "ready"; names: string[] } | { kind: "denied" } | { kind: "failed"; why: string };
let view: View = { kind: "loading" };
const panel = ui.a2ui("containers");

async function load(): Promise<void> {
  try {
    const out = await proc.exec("docker-ps", ["ps", "--all", "--format", "json"]);
    if (out.code !== 0) throw new Error(out.stderr.trim() || `docker ended with ${out.code}`);
    view = { kind: "ready", names: out.stdout.split("\n").filter(Boolean).map((l) => JSON.parse(l).Names) };
  } catch (e) {
    console.warn((e as Error).message);
    view = e instanceof PermissionError && e.code === "denied" ? { kind: "denied" } : { kind: "failed", why: (e as Error).message };
  }
  panel.refresh();
}

panel.render(() => {
  switch (view.kind) {
    case "loading": return <Text tone="muted" text="Reading the containers" />;
    case "denied": return <Empty icon="shield-off" title="Docker is not permitted" text="Allow it in the permissions of this space." />;
    case "failed": return <Empty icon="unplug" title="Docker did not answer" text={view.why}><Button label="Try again" onClick={load} /></Empty>;
    case "ready": return <Text text={view.names.join(", ")} />;
  }
});
void load();
```

Every error of a call that needs a permission has a `code`. Act on it, and never on the words of the message:

| `code` | Means | Do |
|---|---|---|
| `denied` | The user said no. With `permission` `dialog`, a dialog was cancelled or refused | Say what is missing, and go on without it |
| `not-granted` | The manifest does not allow this call, for example an argument that its expression refuses | Correct your space. This is a bug |
| `not-found` | No such file, or the program is not on this machine | Say what to install or create |
| `timeout` | No end within the time limit | Offer "Try again" |
| `too-large` | A file, an answer or an input over its limit | Ask for less |
| `failed` | Everything else | Show the message |

`denied` and `not-granted` come as a `PermissionError`. A program that ran and ended with a code that is not
0, and an answer with status 404, are no errors: look at `out.code` and `res.status`.

## The clipboard

`ui.clipboard.write(text)` works only in the step that a user started: the handler of a button, of a command
or of a canvas event, before its first wait for a timer or a power. Elsewhere it throws. The limit is 1 MiB,
and the user sees "Copied". There is no way to read the clipboard.

When a space can be useful without the power, offer sample data with a clear label. The
[docker-live](../recipes/docker-live.md) recipe does this.

## What the safe mode stops

* No access from the script to the engine, other spaces or the interface of Kubiq.
* Each space runs in a process of its own. That process has no power: it cannot open a file or a
  socket and cannot start a program. Each call of `fs`, `http` and `proc` is checked outside it.
* Memory over `limits.memory_mb` and a step over `limits.step_ms` stop the program. A step that does
  not stop is ended from outside one second later, and the user sees why.
* A space that uses more than half of one processor for a long time is slowed down to that share.
* A path that leaves its root is refused, also through a link.
* An address on the local machine or network needs its own row with a port. A public name that leads
  there is refused.
* A page has its own origin. It cannot load `space.toml` or `src/`, run inline script or `eval`,
  open windows, or reach an address that `[web]` does not name.

The user can also turn off a whole part of the API in the settings: [scopes.md](scopes.md).

Do not try to work around a refusal. Change the manifest, and say in the `description` why the space
needs it.
