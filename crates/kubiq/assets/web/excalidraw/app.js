// app.js — the Excalidraw chrome. A classic script, deliberately: an import map must be in the
// document before any module loads, so nothing here may be a module until the map is injected.
//
// Boot order, and every step of it is load-bearing:
//   1. register the bridge handler and queue whatever arrives before the mount;
//   2. fetch `vendor/importmap.json` — the map the host generated beside the mirror;
//   3. inject it as an inline `<script type="importmap">` carrying the page's CSP nonce.
//      `dist/prod/index.js` imports 32 bare specifiers a browser cannot resolve, and the map is
//      also what collapses the stray React copies `+esm` hard-pins onto one;
//   4. set `window.EXCALIDRAW_ASSET_PATH` to an *absolute* URL of the directory holding `fonts/`.
//      A `/`-relative value resolves against `location.origin` and throws; any font it then fails
//      to find is a silent attempt at `esm.sh`, which the CSP turns into a loud one;
//   5. link `index.css` (its four Assistant faces are relative `url("./fonts/…")`, which is why
//      the stylesheet must be loaded from inside the mirror and not copied);
//   6. dynamically import React, react-dom/client and the entry point, and mount.
//
// A second, read-only mode serves Mermaid's `Interactive` position. An `open` frame with
// `format: "mermaid"` carries Mermaid source, not a scene: the page converts it with the
// `@excalidraw/mermaid-to-excalidraw` package that is already in this bundle, draws the result
// with a clean look (no roughness, a normal font) and lets the user drag it about. Nothing goes
// back: no `dirty`, no `changed`, no `save`, no Save button. A `reload` converts the new source
// and the positions reset. A source that does not convert is a plain message over the canvas.
//
// There is no service worker. There is one module worker — Excalidraw's font subsetting, built
// from `import.meta.url`, so it is same-origin and `default-src 'self'` already permits it; it is
// wrapped upstream in a try/catch with a main-thread fallback. Nothing here constructs a worker.
(function () {
  "use strict";

  // The mirror's layout, and the one place this page names a version. `crates/kubiq` cannot depend
  // on `crates/kubiq-host`, so the host's `manifest::ASSET_SUBPATH` cannot be read from here; this
  // must equal it. A version bump that moves the directory shows up as the explicit failure
  // below rather than as a blank page.
  var DIST = "vendor/npm/@excalidraw/excalidraw@0.18.1/dist/prod/";
  var IMPORT_MAP = "vendor/importmap.json";

  // How long the drawing must be still before the document is serialised. `onChange` fires
  // continuously; `dirty` goes out on the first change, `changed` only on idle.
  var IDLE_MS = 600;

  var failure = document.getElementById("failure");
  var rootEl = document.getElementById("root");
  var nonce = (document.getElementById("kubiq-app") || {}).dataset;
  nonce = nonce ? nonce.nonce : "";

  var queued = [];
  var handle = function (frame) {
    queued.push(frame);
  };
  window.kubiq.on(function (frame) {
    handle(frame);
  });

  function post(frame) {
    window.kubiq.post(frame);
  }

  function fail(message) {
    failure.hidden = false;
    failure.textContent = "Excalidraw could not start.\n\n" + message;
    post({ type: "error", message: String(message) });
  }

  /// A message over the canvas that the page itself can take back, unlike `fail`: the Mermaid
  /// mode shows a source that does not convert here, and the next source that does clears it.
  function notice(message) {
    if (message) {
      failure.textContent = message;
      failure.hidden = false;
    } else {
      failure.hidden = true;
      failure.textContent = "";
    }
  }

  // --- Scene comparison -------------------------------------------------------------------
  //
  // Excalidraw reserialises the whole document: key order, a `version`/`versionNonce` pair bumped
  // on every element it touches, `appState` fields the file may never have carried. Writing that
  // into the buffer on every change would mark a tab dirty for having been looked at, so the
  // buffer is written only when this signature actually moves. It does not make the diff small.

  var VOLATILE = { version: true, versionNonce: true, updated: true };

  function stable(value) {
    if (value === null || typeof value !== "object") return JSON.stringify(value);
    if (Array.isArray(value)) return "[" + value.map(stable).join(",") + "]";
    var keys = Object.keys(value).sort();
    var parts = [];
    for (var i = 0; i < keys.length; i++) {
      parts.push(JSON.stringify(keys[i]) + ":" + stable(value[keys[i]]));
    }
    return "{" + parts.join(",") + "}";
  }

  /// The comparable shape of a serialised document: its elements without the churn counters, and
  /// the `appState` subset Excalidraw itself chose to persist.
  function signature(doc) {
    var elements = (doc.elements || []).map(function (element) {
      var out = {};
      Object.keys(element).forEach(function (key) {
        if (!VOLATILE[key]) out[key] = element[key];
      });
      return out;
    });
    return stable({ elements: elements, appState: doc.appState || {}, files: doc.files || {} });
  }

  // --- Mount ------------------------------------------------------------------------------

  function injectImportMap(text) {
    var el = document.createElement("script");
    el.type = "importmap";
    if (nonce) el.nonce = nonce;
    el.textContent = text;
    // Before any module is loaded, and before the stylesheet, so nothing can race it.
    document.head.appendChild(el);
  }

  function linkStylesheet() {
    var link = document.createElement("link");
    link.rel = "stylesheet";
    link.href = DIST + "index.css";
    document.head.appendChild(link);
  }

  function boot() {
    return fetch(IMPORT_MAP)
      .then(function (res) {
        if (!res.ok) throw new Error(IMPORT_MAP + ": HTTP " + res.status);
        return res.text();
      })
      .then(function (text) {
        injectImportMap(text);

        // Absolute, and pointing at the directory that contains `fonts/`.
        window.EXCALIDRAW_ASSET_PATH = new URL(DIST, document.baseURI).href;
        linkStylesheet();

        return Promise.all([
          import("react"),
          import("react-dom/client"),
          import("./" + DIST + "index.js"),
        ]);
      })
      .then(function (mods) {
        // `+esm` output exposes CommonJS packages as a default export and a set of named ones;
        // which of the two carries the members differs per package, so take whichever does.
        var react = mods[0].createElement ? mods[0] : mods[0].default;
        var reactDom = mods[1].createRoot ? mods[1] : mods[1].default;
        mount(react, reactDom, mods[2]);
      });
  }

  function mount(React, ReactDOM, Excal) {
    if (!Excal || !Excal.Excalidraw) {
      throw new Error("the bundle exports no Excalidraw component");
    }

    var api = null;
    var theme = "light";
    var baseline = null; // the signature of what is in the buffer
    var envelope = {}; // the file's own `source` and `type`, preserved across a round trip
    var dirty = false;
    var idle = null;
    var root = ReactDOM.createRoot(rootEl);
    // `"mermaid"` once an `open` frame says the document is Mermaid source. The page is then
    // read-only. `null` is the editing mode.
    var format = null;
    // Whether an `open` frame has arrived. Until it has, the format is unknown, so no Save
    // button is drawn: it would flash in the read-only mode.
    var opened = false;
    // Bumped on each Mermaid conversion, so a slow one that lands after a newer one is dropped.
    var generation = 0;
    // The component's React key. Bumped to mount a fresh canvas — see `freshCanvas`.
    var epoch = 0;
    // Whether the canvas holds files a Mermaid conversion added.
    var holdsFiles = false;

    function draw() {
      root.render(
        React.createElement(Excal.Excalidraw, {
          key: epoch,
          theme: theme,
          excalidrawAPI: function (value) {
            api = value;
          },
          onChange: changed,
          // The panel's own header is above this page, not in it, so the one action that has to
          // be reachable from inside the drawing gets a button of its own beside the toolbar.
          // The Mermaid mode saves nothing, so it has no button, and neither has a page that
          // does not yet know its mode.
          renderTopRightUI: function () {
            if (!opened || format) return null;
            return React.createElement(
              "button",
              {
                className: "kubiq-save",
                title: "Save this drawing to the file",
                onClick: save,
              },
              "Save",
            );
          },
        }),
      );
    }

    function serialise() {
      if (!api) return null;
      var text = Excal.serializeAsJSON(
        api.getSceneElements(),
        api.getAppState(),
        api.getFiles(),
        "local",
      );
      var doc = JSON.parse(text);
      // Mitigation (b): the file's own `source` and `type` survive, rather than the editor's.
      if (envelope.source !== undefined) doc.source = envelope.source;
      if (envelope.type !== undefined) doc.type = envelope.type;
      return doc;
    }

    function flush() {
      idle = null;
      var doc = serialise();
      if (!doc) return;
      var now = signature(doc);
      // Mitigation (a): a document merely opened and looked at never reaches the buffer.
      if (now === baseline) return;
      baseline = now;
      post({ type: "changed", document: JSON.stringify(doc, null, 2) + "\n" });
    }

    /// Write what is on screen now, rather than what the debounce last sent.
    ///
    /// The baseline moves with it, so the change that has just been written is not sent a second
    /// time by the idle timer that was already running.
    function save() {
      if (format) return; // the source is the document, so a drag is not an edit
      if (idle) {
        clearTimeout(idle);
        idle = null;
      }
      var doc = serialise();
      if (!doc) return;
      baseline = signature(doc);
      dirty = false;
      post({ type: "save", document: JSON.stringify(doc, null, 2) + "\n" });
    }

    function changed() {
      if (format) return; // read-only, so nothing goes back
      if (baseline === null) return; // still loading the scene
      if (!dirty) {
        var doc = serialise();
        if (doc && signature(doc) === baseline) return;
        dirty = true;
        post({ type: "dirty" });
      }
      if (idle) clearTimeout(idle);
      idle = setTimeout(flush, IDLE_MS);
    }

    // --- Mermaid mode ------------------------------------------------------------------------

    /// The font the converted text is set in: Excalidraw's "Normal" face, which this bundle
    /// carries under `fonts/`, or the system sans-serif where an older build has no such entry.
    function plainFont() {
      var families = Excal.FONT_FAMILY || {};
      return families.Nunito || families.Helvetica || undefined;
    }

    /// The clean look, set on the skeleton before it is converted, so text is measured in the
    /// font it is drawn in and every shape and arrow is drawn without the hand-drawn jitter.
    function plainSkeleton(element) {
      var font = plainFont();
      var out = Object.assign({}, element, { roughness: 0 });
      if (font !== undefined) {
        if (out.type === "text") out.fontFamily = font;
        if (out.label) out.label = Object.assign({}, out.label, { fontFamily: font });
      }
      return out;
    }

    /// Run `then` on a canvas that holds no files. Excalidraw's API can add a file but never
    /// remove one, so the image of each unsupported diagram would pile up across reloads. A
    /// canvas that holds any is mounted afresh under a new key, and `then` waits for its API.
    /// A call that arrives while a remount is still under way waits for the same API.
    function freshCanvas(then) {
      if (holdsFiles) {
        holdsFiles = false;
        epoch += 1;
        api = null;
        draw();
      }
      (function wait() {
        if (!api) {
          setTimeout(wait, 50);
          return;
        }
        then();
      })();
    }

    /// An empty canvas with a message over it.
    function showProblem(mine, message) {
      freshCanvas(function () {
        if (mine !== generation) return;
        api.updateScene({ elements: [] });
        notice(message);
      });
    }

    function loadMermaid(text) {
      var mine = ++generation;
      var source = text || "";
      if (!source.trim()) {
        showProblem(mine, "The Mermaid file is empty. Add a diagram to it.");
        return;
      }
      import("@excalidraw/mermaid-to-excalidraw")
        .then(function (mod) {
          var convert = mod.parseMermaidToExcalidraw || (mod.default || {}).parseMermaidToExcalidraw;
          if (!convert) throw new Error("the converter exports no parseMermaidToExcalidraw");
          // Excalidraw's own Mermaid dialog retries with double quotes made single, because the
          // parser refuses some double-quoted labels. Do the same, so both convert the same set.
          // The first error is the one reported: it names the source as the user wrote it.
          return convert(source).catch(function (first) {
            return convert(source.replace(/"/g, "'")).catch(function () {
              throw first;
            });
          });
        })
        .then(function (result) {
          if (mine !== generation) return;
          var skeleton = (result.elements || []).map(plainSkeleton);
          var elements = Excal.convertToExcalidrawElements(skeleton, { regenerateIds: true });
          freshCanvas(function () {
            if (mine !== generation) return;
            notice(null);
            api.updateScene({
              elements: elements,
              appState: { currentItemRoughness: 0, currentItemFontFamily: plainFont() },
            });
            // A diagram family the converter cannot take apart comes back as one image element
            // and its file: drawn, but not draggable piece by piece.
            if (result.files && Object.keys(result.files).length) {
              api.addFiles(Object.values(result.files));
              holdsFiles = true;
            }
            api.scrollToContent(elements, { fitToContent: true });
          });
        })
        .catch(function (err) {
          if (mine !== generation) return;
          showProblem(
            mine,
            "The converter failed on the Mermaid source. Check the syntax, then try again.\n\n" +
              (err && err.message ? err.message : String(err)),
          );
        });
    }

    function load(text) {
      if (format) {
        loadMermaid(text);
        return;
      }
      var parsed;
      try {
        parsed = text && text.trim() ? JSON.parse(text) : {};
      } catch (err) {
        post({ type: "error", message: "not a readable Excalidraw document: " + err });
        return;
      }
      envelope = { source: parsed.source, type: parsed.type };
      var scene = Excal.restore
        ? Excal.restore(parsed, null, null)
        : {
            elements: parsed.elements || [],
            appState: parsed.appState || {},
            files: parsed.files || {},
          };
      baseline = null;
      dirty = false;
      if (idle) {
        clearTimeout(idle);
        idle = null;
      }
      api.updateScene({ elements: scene.elements, appState: scene.appState });
      if (scene.files && Object.keys(scene.files).length) api.addFiles(Object.values(scene.files));
      // The baseline is what the editor makes of the file, not the file — otherwise `restore`'s
      // own normalisation would read as an edit the moment the scene lands.
      baseline = signature(serialise() || {});
    }

    function apply(frame) {
      if (!frame || typeof frame.type !== "string") return;
      switch (frame.type) {
        case "open":
          // The format is settled here, before the first draw, so the Save button never shows
          // in the read-only mode.
          format = frame.format === "mermaid" ? "mermaid" : null;
          opened = true;
          if (frame.palette) theme = frame.palette === "dark" ? "dark" : "light";
          draw();
          load(frame.document);
          break;
        case "reload":
          load(frame.document);
          break;
        case "palette":
          theme = frame.palette === "dark" ? "dark" : "light";
          draw();
          break;
        case "save_requested":
          save();
          break;
        default:
          // A frame from a newer interface. Dropped, exactly as the Rust side drops ours.
          break;
      }
    }

    // ⌘S, ⌘W, ⌘K and their Ctrl forms never reach GPUI: while the webview has the keyboard the native view
    // swallows the chord, so the page is the only place that can hear it. Captured, so the
    // component's own handlers cannot take it first.
    document.addEventListener(
      "keydown",
      function (event) {
        if (!(event.metaKey || event.ctrlKey) || event.shiftKey || event.altKey) return;
        // Save, close and search are Kubiq's; every other chord belongs to the editor.
        if (event.key === "s") {
          event.preventDefault();
          event.stopPropagation();
          save();
        } else if (event.key === "w" || event.key === "k") {
          event.preventDefault();
          event.stopPropagation();
          window.kubiq.post({ type: "shortcut", key: event.key });
        }
      },
      true,
    );

    draw();

    // The component calls `excalidrawAPI` during its first render; wait for it rather than
    // assuming, then drain whatever arrived while the bundle was still downloading.
    var waited = 0;
    (function ready() {
      if (!api) {
        if ((waited += 50) > 30000) {
          fail("the component mounted but never handed over its API");
          return;
        }
        setTimeout(ready, 50);
        return;
      }
      handle = apply;
      queued.forEach(apply);
      queued = [];
      post({ type: "ready" });
    })();
  }

  try {
    boot().catch(function (err) {
      fail(err && err.stack ? err.stack : String(err));
    });
  } catch (err) {
    fail(err && err.stack ? err.stack : String(err));
  }
})();
