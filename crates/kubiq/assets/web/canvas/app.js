// app.js — the chrome of the canvas tenant (D295).
//
// This page has the token of the bridge, and it frames the stage, which runs code that an agent
// wrote. **It trusts nothing that comes from the stage.** Each message has a known method, a limit
// on its size and a limit on its rate, and each text is shown as text. The pins and the comments are
// drawn here, above the frame, so the page cannot change them.
(function () {
  "use strict";

  // The limits of kubiq_proto::canvas.
  var EVENT_BYTES = 8 * 1024;
  var SNAPSHOT_BYTES = 4 * 1024 * 1024;
  var TEXT_BYTES = 16 * 1024;
  var HUNG_BEATS = 5;
  var START_MS = 20000;

  var $ = function (id) { return document.getElementById(id); };
  var stageUrl = document.body.dataset.stage;
  var post = window.kubiq.post;

  var doc = null;
  var comments = [];
  var palette = null;
  var pins = {};
  // The one stage that runs. Everything about it goes when it goes.
  var stage = null;
  var asked = 0;

  // ── the stage ─────────────────────────────────────────────────────────────────────────────────

  function stop() {
    if (!stage) return;
    clearInterval(stage.beat);
    clearTimeout(stage.late);
    stage.frame.remove();
    Object.keys(stage.waiting).forEach(function (id) { stage.waiting[id](null); });
    stage = null;
    pins = {};
    drawPins();
  }

  function start() {
    stop();
    say(null);
    if (!doc) return;
    // A canvas that the agent has not written yet.
    if (!doc.files || !doc.files["index.html"]) return;
    var frame = document.createElement("iframe");
    frame.setAttribute("sandbox", "allow-scripts");
    frame.setAttribute("referrerpolicy", "no-referrer");
    frame.setAttribute("title", "Canvas page");
    var mine = (stage = {
      frame: frame, ready: false, drawn: false, guard: null, line: null, errors: [], waiting: {}, missed: 0, hung: false,
      tokens: {}, dropped: false,
    });
    mine.late = setTimeout(function () {
      if (stage === mine && !mine.ready) fail("The page did not start.");
    }, START_MS);
    mine.beat = setInterval(function () { beat(mine); }, 1000);
    frame.src = stageUrl;
    $("stage").append(frame);
  }

  function tell(method, params) {
    // The origin of a sandboxed frame is opaque, so there is no origin to name. The frame can only
    // hold the stage, because the policy of this page permits no other address.
    if (stage && stage.ready) stage.frame.contentWindow.postMessage({ jsonrpc: "2.0", method: method, params: params }, "*");
  }

  // The stage ended. Its last picture is gone, so the notice says why.
  function fail(message, page) {
    stop();
    say(message);
    report(message, page);
  }

  // `page` is true when the page wrote the text or a part of it, so that the panel can say so.
  function report(message, page) {
    post({ type: "error", message: message, page: page === true });
  }

  function say(message) {
    $("notice").hidden = !message;
    $("notice").querySelector("p").textContent = message || "";
  }
  $("notice").querySelector("button").onclick = start;

  // A page in a loop does not answer. The count is in beats and not in time, because the browser
  // slows the clock of a page that nobody sees.
  function beat(mine) {
    if (stage !== mine || !mine.ready) return;
    mine.missed++;
    tell("ping", {});
    if (mine.hung || mine.missed <= HUNG_BEATS) return;
    mine.hung = true;
    say("The page does not answer. It can be in a loop.");
    post({ type: "hung" });
  }

  // Where the stage has the same thread as this page, a loop stops this page too. Only a worker sees
  // that. The policy permits one other script, and this is the one place that names it.
  var watch = new Worker(window.trustedTypes
    ? trustedTypes.createPolicy("kubiq-watch", { createScriptURL: function () { return "watch.js"; } }).createScriptURL("")
    : "watch.js");
  function alive() { watch.postMessage({ hidden: document.hidden }); }
  setInterval(alive, 1000);
  document.addEventListener("visibilitychange", alive);

  // ── messages from the stage ───────────────────────────────────────────────────────────────────

  // For each method: how many at once, and how many more in each second.
  var RATE = { event: [20, 5], anchor: [60, 30], snapshot: [4, 2], error: [30, 5], pong: [10, 5], ready: [1, 0], drawn: [1, 0], guard: [1, 0], window: [500, 50] };

  function permitted(method) {
    if (!Object.prototype.hasOwnProperty.call(RATE, method)) return false;
    var now = performance.now();
    var bucket = stage.tokens[method] || (stage.tokens[method] = { left: RATE[method][0], at: now });
    bucket.left = Math.min(RATE[method][0], bucket.left + ((now - bucket.at) / 1000) * RATE[method][1]);
    bucket.at = now;
    if (bucket.left < 1) {
      if (method === "event" && !stage.dropped) {
        stage.dropped = true;
        note("The page sends too many events. The canvas dropped some of them.");
      }
      return false;
    }
    bucket.left--;
    return true;
  }

  function number(value, low, high) {
    value = Number(value);
    return isFinite(value) ? Math.max(low, Math.min(high, value)) : low;
  }
  function text(value, max) { return typeof value === "string" ? value.slice(0, max) : ""; }

  function note(message, page) {
    if (!stage || stage.errors.indexOf(message) !== -1 || stage.errors.length >= 50) return;
    stage.errors.push(message);
    // The panel shows the first ones. `Looked` carries them all.
    if (stage.errors.length <= 5) report(message, page);
  }

  var receive = {
    guard: function (params, event) {
      stage.guard = event.ports[0];
      stage.line = event.ports[1];
      if (!stage.guard || !stage.line) return fail("The page did not start.");
      var mine = stage;
      // The page goes to another address. Remove its frame before the browser acts on that.
      stage.guard.onmessage = function () {
        if (stage === mine) fail("The page tried to go to another address. A canvas has no network.");
      };
      // Each message after `ready`. prelude.js makes the text and limits its length and its rate.
      stage.line.onmessage = function (event) {
        if (stage !== mine || !mine.ready || typeof event.data !== "string") return;
        var message = null;
        try { message = JSON.parse(event.data); } catch (error) { return; }
        if (message && message.method !== "ready" && message.method !== "guard") take(message);
      };
    },
    ready: function () {
      if (!stage.guard) return fail("The page did not start.");
      stage.ready = true;
      tell("scene", { files: doc.files, data: doc.data, palette: palette, revision: doc.revision });
      track();
    },
    drawn: function () { stage.drawn = true; },
    pong: function () {
      stage.missed = 0;
      if (!stage.hung) return;
      stage.hung = false;
      say(null);
      post({ type: "awake" });
    },
    event: function (params) {
      var name = text(params.name, 64);
      var value = params.value === undefined ? null : params.value;
      var size;
      try { size = new Blob([JSON.stringify(value)]).size; } catch (error) { return note("The page emitted an event that is not JSON."); }
      if (!name) return;
      if (size > EVENT_BYTES) return note("The event " + name + " is too large. The limit is 8 KiB.", true);
      post({ type: "event", revision: doc.revision, name: name, value: value });
    },
    anchor: function (params) {
      if (params.hover) return outline(params.hover);
      if (params.picked) return picked(params.picked);
      if (!Array.isArray(params.pins)) return;
      pins = {};
      params.pins.slice(0, 200).forEach(function (pin) {
        if (!pin || typeof pin !== "object") return;
        pins[number(pin.number, 0, 1e9)] = pin.detached ? null : { x: number(pin.x, -1e6, 1e6), y: number(pin.y, -1e6, 1e6) };
      });
      drawPins();
    },
    snapshot: function (params) {
      var answer = stage.waiting[params.id];
      if (!answer) return;
      delete stage.waiting[params.id];
      var made = params.picture || {};
      var picture = null;
      if (typeof made.svg === "string" && new Blob([made.svg]).size <= SNAPSHOT_BYTES) picture = { Svg: made.svg };
      else if (typeof made.png === "string" && made.png.length <= SNAPSHOT_BYTES && /^[A-Za-z0-9+/]+=*$/.test(made.png)) picture = { Png: made.png };
      var found = Array.isArray(params.findings) ? params.findings : [];
      answer({ picture: picture, findings: found.slice(0, 30).map(function (one) { return text(one, 300); }).filter(Boolean) });
    },
    error: function (params) {
      var message = text(params.message, 500);
      if (!message) return;
      // No code of the page runs before `ready`. After it, the page can forge this message.
      if (params.fatal === true) return fail(message, stage.ready);
      note(message, stage.ready);
    },
  };

  function take(message, event) {
    if (!message || typeof message.method !== "string" || !Object.prototype.hasOwnProperty.call(receive, message.method)) return;
    if (!permitted(message.method)) return;
    receive[message.method](message.params && typeof message.params === "object" ? message.params : {}, event);
  }

  // The start of a stage. These messages come before any code of the page runs. **After `ready` this
  // does not touch `event.data`**: to read a large object of the page takes seconds, and in that time
  // a page can go to another address and nothing removes its frame.
  window.addEventListener("message", function (event) {
    if (!stage || event.source !== stage.frame.contentWindow) return;
    if (stage.ready) {
      if (!permitted("window")) fail("The page sent too many messages.");
      return;
    }
    var message = event.data;
    if (!message || message.jsonrpc !== "2.0") return;
    if (message.method === "ready" || message.method === "error" || message.method === "guard") take(message, event);
  });

  // Asks the stage for a picture. The answer is null when it does not come.
  function picture(look, answer) {
    if (!stage || !stage.ready) return answer(null);
    var mine = stage;
    var id = ++asked;
    mine.waiting[id] = answer;
    tell("snapshot", { id: id, look: look });
    setTimeout(function () {
      if (!mine.waiting[id]) return;
      delete mine.waiting[id];
      answer(null);
    }, 8000);
  }

  // A look can come directly after a new revision. Wait for the page, but not for ever.
  function look(id) {
    var mine = stage;
    var from = performance.now();
    var revision = doc ? doc.revision : 0;
    var reply = function (made) {
      var errors = mine ? mine.errors.slice() : [];
      // A stage that ended left its reason in the notice.
      if (!made) errors.push($("notice").querySelector("p").textContent || (doc && doc.files["index.html"] ? "The page did not answer." : "The canvas has no page yet."));
      post({ type: "looked", look: id, looked: { revision: revision, snapshot: made ? made.picture : null, errors: errors, findings: made ? made.findings : [] } });
    };
    (function wait() {
      if (!mine || stage !== mine || mine.hung) return reply(null);
      if (!mine.drawn && performance.now() - from < 4000) return setTimeout(wait, 100);
      // An animation needs a moment for its first frames.
      setTimeout(function () { picture(true, reply); }, 700);
    })();
  }

  // ── comments ──────────────────────────────────────────────────────────────────────────────────

  function el(tag, props) {
    var made = Object.assign(document.createElement(tag), props);
    for (var i = 2; i < arguments.length; i++) if (arguments[i]) made.append(arguments[i]);
    return made;
  }

  function track() {
    tell("anchor", {
      track: comments.map(function (comment) {
        var a = comment.anchor;
        return { number: comment.number, data_id: a.data_id, path: a.path, text: a.text, x: a.x, y: a.y, current: a.revision === (doc && doc.revision) };
      }),
    });
  }

  function drawPins() {
    $("pins").replaceChildren.apply($("pins"), comments.filter(function (comment) {
      return !comment.resolved && pins[comment.number];
    }).map(function (comment) {
      var at = pins[comment.number];
      var pin = el("button", { type: "button", className: "pin", textContent: comment.number });
      pin.style.left = at.x + "px";
      pin.style.top = at.y + "px";
      pin.setAttribute("aria-label", "Comment " + comment.number);
      pin.onclick = function () { thread(comment.number); };
      return pin;
    }));
    var lost = comments.filter(detached).length;
    $("tray").hidden = !comments.length;
    $("tray").textContent = "Comments " + comments.length + (lost ? ", " + lost + " detached" : "");
  }
  function detached(comment) { return !comment.resolved && pins[comment.number] === null; }

  // What the panel shows: a new comment, one thread, or the list.
  var shown = null;
  function show(what, at, parts) {
    var panel = $("panel");
    shown = what;
    panel.replaceChildren.apply(panel, parts);
    panel.hidden = false;
    var box = panel.getBoundingClientRect();
    var x = at ? at.x + 12 : innerWidth - box.width - 8;
    var y = at ? at.y : innerHeight - box.height - 44;
    panel.style.left = Math.max(8, Math.min(innerWidth - box.width - 8, x)) + "px";
    panel.style.top = Math.max(8, Math.min(innerHeight - box.height - 8, y)) + "px";
    var field = panel.querySelector("textarea");
    if (field) field.focus();
  }
  function hide() {
    shown = null;
    $("panel").hidden = true;
    $("panel").replaceChildren();
    outline(null);
  }

  function title(name) {
    var close = el("button", { type: "button", className: "item", textContent: "Close", onclick: hide });
    close.style.width = "auto";
    return el("header", {}, el("strong", { textContent: name }), close);
  }
  // A text field with one action. The host refuses a longer text.
  function field(label, action, send, more) {
    var area = el("textarea", { placeholder: label });
    area.setAttribute("aria-label", label);
    var go = el("button", { type: "button", className: "main", textContent: action, disabled: true });
    var submit = function () {
      var value = area.value.trim();
      if (value && !go.disabled) send(value);
    };
    area.oninput = function () { go.disabled = !area.value.trim() || new Blob([area.value]).size > TEXT_BYTES; };
    area.onkeydown = function (event) {
      if (event.key === "Enter" && (event.metaKey || event.ctrlKey)) submit();
    };
    go.onclick = submit;
    return [area, el("div", { className: "row" }, more, go)];
  }

  function fresh(anchor, at) {
    show("new", at, [
      title("New comment"),
      anchor.text ? el("p", { className: "quote quiet", textContent: anchor.text }) : "",
    ].concat(field("What should change here?", "Send", function (value) {
      post({ type: "comment", anchor: anchor, text: value });
      hide();
    })));
  }

  function thread(id, keep) {
    var comment = comments.find(function (one) { return one.number === id; });
    if (!comment) return hide();
    // A new entry from the agent must not take the text that the user types.
    var typed = keep && $("panel").querySelector("textarea") ? $("panel").querySelector("textarea").value : "";
    var parts = [title("Comment " + id + (comment.resolved ? ", resolved" : ""))];
    if (detached(comment)) parts.push(el("p", { className: "quiet entry", textContent: "Detached. The page does not have this element any more." }));
    if (comment.anchor.text) parts.push(el("p", { className: "quote quiet", textContent: comment.anchor.text }));
    comment.thread.forEach(function (entry) {
      parts.push(el("div", { className: "quiet", textContent: entry.from_agent ? "Agent" : "You" }), el("p", { className: "entry", textContent: entry.text }));
    });
    var resolve = el("button", { type: "button", textContent: comment.resolved ? "Open again" : "Resolve" });
    resolve.onclick = function () {
      post({ type: "resolve", number: id, resolved: !comment.resolved });
      hide();
    };
    parts = parts.concat(field("Reply", "Reply", function (value) {
      post({ type: "reply", number: id, text: value });
      $("panel").querySelector("textarea").value = "";
    }, resolve));
    show(id, pins[id], parts);
    if (typed) {
      var area = $("panel").querySelector("textarea");
      area.value = typed;
      area.oninput();
    }
  }

  function list() {
    show("list", null, [title("Comments")].concat(comments.map(function (comment) {
      var state = comment.resolved ? "Resolved" : detached(comment) ? "Detached" : "";
      var item = el("button", { type: "button", className: "item" },
        el("strong", { textContent: comment.number + "  " }),
        document.createTextNode(((comment.thread[0] || {}).text || "").slice(0, 80)),
        state ? el("div", { className: "quiet", textContent: state }) : null);
      item.onclick = function () { thread(comment.number); };
      return item;
    })));
  }
  $("tray").onclick = function () { if (shown === "list") hide(); else list(); };

  // ── comment mode ──────────────────────────────────────────────────────────────────────────────

  var picking = false;
  var pickedAt = null;
  function mode(on, quiet) {
    if (picking === on) return;
    picking = on;
    $("pick").hidden = !on;
    if (on) hide();
    else outline(null);
    if (!quiet) post({ type: "comment_mode", on: on });
  }
  function outline(box) {
    $("outline").hidden = !box;
    if (!box) return;
    $("outline").style.left = number(box.x, -1e5, 1e5) + "px";
    $("outline").style.top = number(box.y, -1e5, 1e5) + "px";
    $("outline").style.width = number(box.w, 0, 1e5) + "px";
    $("outline").style.height = number(box.h, 0, 1e5) + "px";
  }
  var moved = 0;
  $("pick").onpointermove = function (event) {
    if (event.timeStamp - moved < 50) return;
    moved = event.timeStamp;
    tell("anchor", { x: event.clientX, y: event.clientY });
  };
  $("pick").onclick = function (event) {
    pickedAt = { x: event.clientX, y: event.clientY };
    tell("anchor", { x: event.clientX, y: event.clientY, pick: true });
  };
  function picked(anchor) {
    // Only a click of the user starts a comment. The page cannot open this form by itself.
    if (!picking || !pickedAt) return;
    var at = pickedAt;
    pickedAt = null;
    mode(false);
    fresh({
      data_id: text(anchor.data_id, 200) || null,
      path: text(anchor.path, 2000) || null,
      text: Array.from(text(anchor.text, 400)).slice(0, 200).join(""),
      x: number(anchor.x, 0, 1),
      y: number(anchor.y, 0, 1),
      revision: doc.revision,
    }, at);
  }

  window.addEventListener("keydown", function (event) {
    if (event.key === "Escape") {
      if (picking) mode(false);
      else hide();
    }
    // `⌘W` and `⌘K` do not reach the window while this page has the keyboard. The stage does not
    // send them, because a page could then close its own tab.
    if ((event.metaKey || event.ctrlKey) && !event.shiftKey && !event.altKey && (event.key === "w" || event.key === "k")) {
      event.preventDefault();
      post({ type: "shortcut", key: event.key });
    }
  });

  // ── frames from the interface ─────────────────────────────────────────────────────────────────

  function paint(next) {
    if (!next) return;
    palette = next;
    var root = document.documentElement.style;
    root.colorScheme = next.mode;
    Object.keys(next.vars).forEach(function (name) { root.setProperty(name, next.vars[name]); });
  }
  function discuss(next) {
    comments = next || [];
    track();
    drawPins();
    if (typeof shown === "number") thread(shown, true);
    else if (shown === "list") list();
  }

  var handlers = {
    open: function (frame) {
      doc = frame.doc;
      paint(frame.palette);
      start();
      discuss(frame.comments);
    },
    doc: function (frame) {
      doc = frame.doc;
      mode(false);
      start();
      drawPins();
    },
    data: function (frame) {
      if (!doc) return;
      doc.data = frame.data;
      tell("data", { data: frame.data });
    },
    comments: function (frame) { discuss(frame.comments); },
    palette: function (frame) {
      paint(frame.palette);
      tell("palette", { palette: palette });
    },
    comment_mode: function (frame) { mode(!!frame.on, true); },
    look: function (frame) { look(frame.look); },
    snapshot: function () {
      picture(false, function (made) {
        if (made && made.picture) post({ type: "snapshot", snapshot: made.picture });
        else report("The page has no picture of itself. It needs an svg or a canvas element, or kubiq.snapshot.");
      });
    },
    reload: start,
  };
  window.kubiq.on(function (frame) {
    if (frame && Object.prototype.hasOwnProperty.call(handlers, frame.type)) handlers[frame.type](frame);
  });

  post({ type: "ready" });
})();
