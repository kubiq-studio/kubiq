// The bridge of a page: `window.space`. The origin injects it as the first script of every page.
// Types: page.d.ts. The other end: crates/kubiq-spaces/src/html/origin.rs.
(() => {
  "use strict";
  const me = document.currentScript;
  const holder = me.previousElementSibling;
  const boot = JSON.parse(holder.textContent);
  holder.remove();
  me.remove();

  const send = window.fetch.bind(window);
  const base = boot.base;
  const MESSAGE = 4 << 20; // bytes of one message
  const BATCH = 1 << 20; // characters of one request, three bytes each at most
  const QUEUE = 10_000;
  const CALLS = 256;
  const HELD = 256;
  let closed = false;

  // ── to the host ───────────────────────────────────────────────────────────
  // One request at a time, so the order holds. A message leaves the queue when the host says it
  // took it, so a lost request is sent again. The host skips a number it has seen.

  const queue = [];
  let seq = 0;
  let sending = false;
  let last = 0; // the last event read
  let acked = 0; // the last event the host knows we read
  let ackDue = false;
  let ackTimer = 0;
  let lostLines = 0;

  function push(message, optional) {
    if (closed) {
      if (optional) return;
      throw new Error("The space is closed.");
    }
    if (queue.length >= QUEUE) {
      if (optional) return void lostLines++;
      throw new Error("Too many messages of the page wait. Send fewer.");
    }
    const text = JSON.stringify(message);
    if (text.length * 3 > MESSAGE && new Blob([text]).size > MESSAGE) {
      throw new RangeError("One message holds 4 MiB.");
    }
    queue.push({ s: ++seq, text });
    if (!sending) {
      sending = true;
      queueMicrotask(pump);
    }
  }

  const sleep = (ms) => new Promise((done) => setTimeout(done, ms));

  async function pump() {
    while (!closed && (queue.length || ackDue)) {
      ackDue = false;
      let n = 0;
      let size = 0;
      while (n < queue.length && n < 256 && (n === 0 || size + queue[n].text.length <= BATCH)) {
        size += queue[n++].text.length;
      }
      const ack = last;
      const items = queue.slice(0, n).map((m) => `[${m.s},${m.text}]`);
      try {
        const answer = await send(`${base}_kubiq/send`, {
          method: "POST",
          headers: { "content-type": "application/json" },
          body: `{"load":${boot.load},"ack":${ack},"messages":[${items.join(",")}]}`,
        });
        if (answer.status === 404 || answer.status === 410) {
          close();
        } else if (!answer.ok) {
          // The host cannot read this batch. To send it again would block the queue for ever.
          queue.splice(0, n);
          native.error(`space: ${n} messages were not accepted (${answer.status}).`);
        } else {
          const { accepted, wait } = await answer.json();
          acked = Math.max(acked, ack);
          while (queue.length && queue[0].s <= accepted) queue.shift();
          if (wait) await sleep(wait);
        }
      } catch {
        ackDue = true;
        await sleep(250);
      }
      if (lostLines && queue.length < QUEUE / 2) {
        const text = `${lostLines} console lines of the page were dropped.`;
        lostLines = 0;
        push({ k: "log", level: "warn", text }, true);
      }
    }
    sending = false;
    ackSoon();
  }

  /** The host keeps an event until it hears that the page read it. */
  function ackSoon() {
    if (closed || sending || last === acked) return;
    const now = () => {
      ackTimer = 0;
      ackDue = true;
      if (!sending && !closed) {
        sending = true;
        pump();
      }
    };
    if (last - acked >= 64) now();
    else if (!ackTimer) ackTimer = setTimeout(now, 500);
  }

  // ── from the host ─────────────────────────────────────────────────────────

  const listeners = new Map();
  const held = new Map(); // events of a name nobody has listened to yet
  const calls = new Map();
  let nextCall = 0;

  function run(fn, value) {
    try {
      const out = fn(value);
      if (out && typeof out.then === "function") out.then(undefined, reportError);
    } catch (e) {
      reportError(e);
    }
  }

  function deliver(name, data) {
    const set = listeners.get(name);
    if (set) {
      for (const fn of [...set]) run(fn, data);
      return;
    }
    // The script may speak before the modules of the page have run.
    let list = held.get(name);
    if (!list) held.set(name, (list = []));
    list.push(data);
    if (list.length > HELD) list.shift();
  }

  function close() {
    if (closed) return;
    closed = true;
    source.close();
    queue.length = 0;
    for (const { reject } of calls.values()) reject(new Error("The space is closed."));
    calls.clear();
  }

  const source = new EventSource(`${base}_kubiq/events?load=${boot.load}`);
  source.onmessage = (e) => {
    const id = Number(e.lastEventId);
    if (id <= last) return;
    last = id;
    const m = JSON.parse(e.data);
    if (m.t === "event") deliver(m.name, m.data);
    else if (m.t === "theme") paint(m);
    else if (m.t === "answer") {
      const call = calls.get(m.id);
      calls.delete(m.id);
      if (call) m.ok ? call.resolve(m.value) : call.reject(new Error(m.error));
    }
    ackSoon();
  };
  source.addEventListener("bye", close);
  source.onerror = () => {
    if (source.readyState === EventSource.CLOSED) close();
  };

  // ── the theme ─────────────────────────────────────────────────────────────

  const root = document.documentElement;
  const themeListeners = new Set();
  let theme = { dark: false, tokens: {} };

  function paint({ dark, tokens }) {
    for (const name of Object.keys(theme.tokens)) {
      if (!(name in tokens)) root.style.removeProperty(`--kubiq-${name}`);
    }
    for (const [name, value] of Object.entries(tokens)) root.style.setProperty(`--kubiq-${name}`, value);
    root.style.colorScheme = dark ? "dark" : "light";
    theme = Object.freeze({ dark, tokens: Object.freeze({ ...tokens }) });
    for (const fn of [...themeListeners]) run(fn, theme);
  }
  paint(boot.theme);

  // ── the console ───────────────────────────────────────────────────────────

  const native = {};
  const PLACE = /(https?:\/\/[^\s()]+?):(\d+)(?::(\d+))?\)?$/;

  /** The frames of a stack that are files of the space, as `web/app.js:3:7`. */
  function frames(stack) {
    const out = [];
    for (const line of String(stack || "").split("\n")) {
      const m = PLACE.exec(line.trim());
      if (!m) continue;
      const at = m[1].indexOf(base);
      if (at < 0) continue;
      const file = m[1].slice(at + base.length);
      if (file.startsWith("_kubiq/")) continue;
      const name = /^\s*at (?:async )?(.+?) \(/.exec(line)?.[1] ?? /^([^@\s]+)@/.exec(line.trim())?.[1];
      out.push({ place: `${file}:${m[2]}:${m[3] || 1}`, name });
    }
    return out;
  }

  function show(value) {
    if (typeof value === "string") return value;
    if (value instanceof Error) return `${value.name}: ${value.message}`;
    if (value instanceof Element) return `<${value.tagName.toLowerCase()}${value.id ? `#${value.id}` : ""}>`;
    if (typeof value === "object" && value !== null) {
      const seen = new WeakSet();
      try {
        return JSON.stringify(value, (_, v) => {
          if (typeof v === "bigint") return `${v}n`;
          if (typeof v !== "object" || v === null) return v;
          if (seen.has(v)) return "[seen]";
          seen.add(v);
          return v;
        });
      } catch {
        return Object.prototype.toString.call(value);
      }
    }
    return String(value);
  }

  function log(level, text, place, stack) {
    push({ k: "log", level, text: String(text).slice(0, 8192), place, stack }, true);
  }
  const lines = (list) =>
    list.map((f) => (f.name ? `    at ${f.name} (${f.place})` : `    at ${f.place}`)).join("\n") || undefined;

  for (const level of ["debug", "log", "info", "warn", "error"]) {
    native[level] = console[level].bind(console);
    console[level] = (...args) => {
      native[level](...args);
      const error = args.find((a) => a instanceof Error);
      const from = frames((error || new Error()).stack);
      log(level, args.map(show).join(" "), from[0]?.place, error && lines(from));
    };
  }

  function thrown(prefix, error, place) {
    const from = frames(error?.stack);
    log("error", prefix + show(error), from[0]?.place ?? place, lines(from));
  }

  window.addEventListener(
    "error",
    (e) => {
      if (e instanceof ErrorEvent) {
        const at = e.filename.indexOf(base);
        const place = at < 0 ? undefined : `${e.filename.slice(at + base.length)}:${e.lineno}:${e.colno}`;
        if (e.error === null || e.error === undefined) log("error", e.message, place);
        else thrown("", e.error, place);
        return;
      }
      const url = e.target?.src || e.target?.href;
      if (url) log("error", `The page cannot load ${String(url).split(base).pop()}.`);
    },
    true,
  );
  window.addEventListener("unhandledrejection", (e) => thrown("Unhandled rejection: ", e.reason));
  document.addEventListener("securitypolicyviolation", (e) => {
    const inline = e.blockedURI === "inline";
    const at = e.sourceFile?.indexOf(base) ?? -1;
    log(
      "error",
      inline
        ? "The page policy refused an inline script. Put the script in a file and load it with `src`."
        : `The page policy refused ${e.blockedURI || "a resource"} (${e.effectiveDirective}). \`[web]\` of space.toml names what a page may reach.`,
      at < 0 ? undefined : `${e.sourceFile.slice(at + base.length)}:${e.lineNumber}:${e.columnNumber || 1}`,
    );
  });
  window.open = () => {
    console.warn("A page cannot open a window.");
    return null;
  };

  // A click on a link to a file of the project (`editor.link`) or to a web page. The host opens the
  // file, and Kubiq opens the page in the browser that the user selects.
  document.addEventListener("click", (e) => {
    const link = e.isTrusted && !e.defaultPrevented && e.button === 0 && e.target instanceof Element && e.target.closest("a[href]");
    if (!link) return;
    const file = link.getAttribute("href").startsWith("kubiq://./files/");
    // A page of the space itself has the origin of this one, and it opens here.
    const web = /^https?:$/.test(link.protocol) && link.origin !== location.origin;
    if (!file && !web) return;
    e.preventDefault();
    push({ k: "emit", name: "kubiq:open", data: file ? link.getAttribute("href") : link.href }, true);
  });

  // ── the interface ─────────────────────────────────────────────────────────

  const need = (fn) => {
    if (typeof fn !== "function") throw new TypeError("A listener is a function.");
    return fn;
  };
  const space = Object.freeze({
    data: boot.data,
    get theme() {
      return theme;
    },
    on(name, fn) {
      need(fn);
      name = String(name);
      let set = listeners.get(name);
      if (!set) {
        listeners.set(name, (set = new Set()));
        const early = held.get(name);
        held.delete(name);
        // After this turn, so the rest of the module has run.
        if (early) queueMicrotask(() => early.forEach((data) => deliver(name, data)));
      }
      set.add(fn);
      return () => void set.delete(fn);
    },
    emit(name, data) {
      name = String(name);
      if (name === "kubiq:open") throw new TypeError("`kubiq:open` is a name of Kubiq.");
      push({ k: "emit", name, data: data === undefined ? null : data });
    },
    call(name, ...args) {
      return new Promise((resolve, reject) => {
        if (calls.size >= CALLS) throw new Error(`${CALLS} calls wait for an answer.`);
        const id = ++nextCall;
        push({ k: "call", id, name: String(name), args });
        calls.set(id, { resolve, reject });
      });
    },
    onTheme(fn) {
      themeListeners.add(need(fn));
      return () => void themeListeners.delete(fn);
    },
  });
  Object.defineProperty(window, "space", { value: space, enumerable: true });
})();
