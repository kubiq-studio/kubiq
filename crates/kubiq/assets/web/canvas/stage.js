// stage.js — the helper of a canvas page: `window.kubiq`, and the stage's side of the messages.
//
// It runs after prelude.js and before the page. **It is not a wall.** The page shares this window,
// so it can change each part of this file and forge each message. The chrome (app.js) knows that.
//
// Messages are JSON-RPC notifications over postMessage, as in MCP Apps. After `ready`, those of the
// stage go through a port of prelude.js, as a JSON text.
//   chrome -> stage: scene, data, palette, anchor, snapshot, ping
//   stage -> chrome: ready, event, anchor, snapshot, error, pong
(function () {
  "use strict";

  var open = window.__kubiqOpen;
  delete window.__kubiqOpen;
  if (!open) return;

  var chrome = window.parent;
  var talk = open.talk;
  // The chrome reads the window messages only until `ready`. A saved page reads the last errors too.
  function send(method, params) {
    params = params || {};
    if (method === "ready" || params.fatal) chrome.postMessage({ jsonrpc: "2.0", method: method, params: params }, "*");
    if (method !== "ready") talk(method, params);
  }

  // ── errors ────────────────────────────────────────────────────────────────────────────────────

  var said = 0;
  function complain(message) {
    message = String(message);
    // The browser reports this one when a page changes a size while it measures. It is harmless.
    if (message.indexOf("ResizeObserver loop") !== -1 || said >= 100) return;
    said++;
    send("error", { message: message.slice(0, 500) });
  }
  function words(value) {
    if (value instanceof Error) return value.name + ": " + value.message;
    if (typeof value === "object") try { return JSON.stringify(value); } catch (error) { /* as text */ }
    return String(value);
  }
  addEventListener("error", function (event) {
    if (!event.message) return;
    complain(event.message + (event.lineno ? " (line " + event.lineno + ")" : ""));
  });
  addEventListener("unhandledrejection", function (event) { complain(words(event.reason)); });
  addEventListener("securitypolicyviolation", function (event) {
    // A refused markup throws, and that error already says why.
    if (/trusted-types/.test(event.effectiveDirective)) return;
    complain("The canvas has no network. It refused " + (event.blockedURI || "an address") + " (" + event.effectiveDirective + ").");
  });
  var consoleError = console.error;
  console.error = function () {
    complain(Array.prototype.map.call(arguments, words).join(" "));
    consoleError.apply(console, arguments);
  };

  // ── theme ─────────────────────────────────────────────────────────────────────────────────────

  var BASE =
    ":root{--font-sans:system-ui,sans-serif;--font-mono:ui-monospace,monospace;" +
    "--font-weight-normal:400;--font-weight-medium:500;--font-weight-semibold:600;--font-weight-bold:700;" +
    "--font-text-xs-size:11px;--font-text-sm-size:12px;--font-text-md-size:14px;--font-text-lg-size:16px;" +
    "--font-heading-sm-size:16px;--font-heading-md-size:20px;--font-heading-lg-size:24px;" +
    "--border-radius-sm:4px;--border-radius-md:8px;--border-radius-lg:12px;--border-width-regular:1px}" +
    "body{margin:0;background:var(--color-background-primary);color:var(--color-text-primary);" +
    "font:var(--font-text-md-size)/1.5 var(--font-sans)}" +
    "[data-kubiq-later]{visibility:hidden!important}";

  var mode = "light";
  var theme = {};
  var themeStyle = document.createElement("style");
  var themeListeners = [];
  function paint(palette) {
    if (!palette) return;
    mode = palette.mode === "dark" ? "dark" : "light";
    Object.keys(theme).forEach(function (name) { delete theme[name]; });
    Object.assign(theme, palette.vars);
    // A saved page has only the names of MCP Apps.
    var stand = { "--kubiq-accent": "info", "--kubiq-series-1": "info", "--kubiq-series-2": "success", "--kubiq-series-3": "warning",
      "--kubiq-series-4": "danger", "--kubiq-series-5": "secondary" };
    Object.keys(stand).forEach(function (name) { theme[name] = theme[name] || theme["--color-text-" + stand[name]]; });
    theme["--kubiq-accent-soft"] = theme["--kubiq-accent-soft"] || theme["--color-background-info"];
    theme["--kubiq-on-accent"] = theme["--kubiq-on-accent"] || theme["--color-text-inverse"];
    themeStyle.textContent = BASE + ":root{color-scheme:" + mode + ";" +
      Object.keys(theme).map(function (name) { return name + ":" + theme[name]; }).join(";") + "}";
  }

  // ── data and events ───────────────────────────────────────────────────────────────────────────

  var data = null;
  var files = {};
  var dataListeners = [];
  function call(listeners) {
    var rest = Array.prototype.slice.call(arguments, 1);
    listeners.forEach(function (listener) {
      // One listener that fails does not stop the others.
      try { listener.apply(null, rest); } catch (error) { complain(words(error)); }
    });
  }

  // ── steps ─────────────────────────────────────────────────────────────────────────────────────

  function steps(list) {
    var at = -1;
    var bar = document.createElement("nav");
    bar.setAttribute("aria-label", "Steps");
    bar.setAttribute("data-kubiq", "");
    bar.style.cssText =
      "position:fixed;left:50%;bottom:16px;transform:translateX(-50%);display:flex;align-items:center;gap:12px;" +
      "max-width:calc(100vw - 32px);box-sizing:border-box;padding:6px;border-radius:var(--border-radius-lg);" +
      "background:var(--color-background-secondary);color:var(--color-text-primary);" +
      "border:1px solid var(--color-border-primary);font:var(--font-text-sm-size)/1.4 var(--font-sans);z-index:1000";
    var button = function (name, by) {
      var b = document.createElement("button");
      b.type = "button";
      b.textContent = name;
      b.style.cssText =
        "font:inherit;padding:4px 12px;border:1px solid var(--color-border-primary);border-radius:var(--border-radius-md);" +
        "background:var(--color-background-primary);color:var(--color-text-primary);cursor:pointer";
      b.onclick = function () { go(at + by); };
      return b;
    };
    var back = button("Back", -1);
    var next = button("Next", 1);
    var label = document.createElement("span");
    label.setAttribute("aria-live", "polite");
    bar.append(back, label, next);
    document.body.append(bar);

    function go(to) {
      to = Math.max(0, Math.min(list.length - 1, to));
      if (to === at) return;
      at = to;
      var step = list[at];
      label.textContent = at + 1 + " / " + list.length + (step.title ? "  " + step.title : "");
      back.disabled = at === 0;
      next.disabled = at === list.length - 1;
      back.style.opacity = back.disabled ? 0.4 : 1;
      next.style.opacity = next.disabled ? 0.4 : 1;
      document.querySelectorAll("[data-step]").forEach(function (el) {
        el.toggleAttribute("data-kubiq-later", Number(el.getAttribute("data-step")) > at + 1);
      });
      if (step.run) call([step.run], at, step);
    }
    if (list.length) go(0);
    return {
      go: go,
      next: function () { go(at + 1); },
      back: function () { go(at - 1); },
      get index() { return at; },
    };
  }

  // ── a picture of the page ─────────────────────────────────────────────────────────────────────

  // The styles that a stylesheet can give to a part of an SVG. The picture leaves the page, so each
  // part must carry its own.
  var DRAWN = [
    "fill", "fill-opacity", "fill-rule", "stroke", "stroke-width", "stroke-opacity", "stroke-dasharray",
    "stroke-dashoffset", "stroke-linecap", "stroke-linejoin", "opacity", "color", "font-family", "font-size",
    "font-weight", "font-style", "letter-spacing", "text-anchor", "dominant-baseline", "visibility", "display",
    "marker-start", "marker-mid", "marker-end", "stop-color", "stop-opacity", "paint-order", "transform",
    "transform-origin", "transform-box",
  ];

  function drawSvg(svg) {
    var copy = svg.cloneNode(true);
    var from = [svg].concat(Array.prototype.slice.call(svg.querySelectorAll("*")));
    var to = [copy].concat(Array.prototype.slice.call(copy.querySelectorAll("*")));
    var plain = document.createElementNS("http://www.w3.org/2000/svg", "g");
    svg.append(plain);
    var defaults = {};
    var base = getComputedStyle(plain);
    DRAWN.forEach(function (name) { defaults[name] = base.getPropertyValue(name); });
    plain.remove();
    from.forEach(function (el, i) {
      var style = getComputedStyle(el);
      var parent = i ? getComputedStyle(el.parentNode) : null;
      var text = "";
      DRAWN.forEach(function (name) {
        var value = style.getPropertyValue(name);
        var above = parent ? parent.getPropertyValue(name) : null;
        // Write a value only where the default or the parent does not already give it.
        if (value && (value !== defaults[name] || (above !== null && above !== value))) text += name + ":" + value + ";";
      });
      if (text) to[i].setAttribute("style", text.replace(/"/g, "'"));
      else to[i].removeAttribute("style");
    });
    copy.querySelectorAll("script,style").forEach(function (el) { el.remove(); });
    var box = svg.getBoundingClientRect();
    var view = svg.viewBox.baseVal;
    var x = 0, y = 0, w = box.width, h = box.height;
    if (view && view.width) { x = view.x; y = view.y; w = view.width; h = view.height; }
    else copy.setAttribute("viewBox", "0 0 " + w + " " + h);
    copy.setAttribute("xmlns", "http://www.w3.org/2000/svg");
    copy.setAttribute("width", Math.round(box.width) || w);
    copy.setAttribute("height", Math.round(box.height) || h);
    var ground = document.createElementNS("http://www.w3.org/2000/svg", "rect");
    [["x", x], ["y", y], ["width", w], ["height", h], ["fill", groundOf(svg)]].forEach(function (pair) {
      ground.setAttribute(pair[0], pair[1]);
    });
    copy.prepend(ground);
    return { svg: new XMLSerializer().serializeToString(copy) };
  }

  // A library can draw on several canvas elements, one above the other. Draw them all.
  function drawCanvas(main) {
    var box = main.getBoundingClientRect();
    var scale = Math.min(main.width / box.width || 1, 4096 / Math.max(box.width, box.height, 1));
    var out = document.createElement("canvas");
    var pen;
    for (;;) {
      out.width = Math.max(1, Math.round(box.width * scale));
      out.height = Math.max(1, Math.round(box.height * scale));
      pen = out.getContext("2d");
      pen.fillStyle = groundOf(main);
      pen.fillRect(0, 0, out.width, out.height);
      document.querySelectorAll("canvas").forEach(function (layer) {
        var at = layer.getBoundingClientRect();
        if (!layer.width || !layer.height || at.width === 0) return;
        if (at.right <= box.left || at.left >= box.right || at.bottom <= box.top || at.top >= box.bottom) return;
        pen.drawImage(layer, (at.left - box.left) * scale, (at.top - box.top) * scale, at.width * scale, at.height * scale);
      });
      var png = out.toDataURL("image/png").split(",")[1];
      // The bridge refuses more than 4 MiB.
      if (png.length <= 4 * 1024 * 1024 || scale < 0.2) return { png: png };
      scale /= 1.5;
    }
  }

  function groundOf(el) {
    for (; el; el = el.parentElement) {
      var colour = getComputedStyle(el).backgroundColor;
      if (alpha(colour) > 0.99) return colour;
    }
    return theme["--color-background-primary"] || "Canvas";
  }

  function draw(what) {
    if (what instanceof SVGSVGElement) return drawSvg(what);
    if (what instanceof HTMLCanvasElement) return drawCanvas(what);
    if (typeof what === "string") {
      if (what.indexOf("data:image/png;base64,") === 0) return { png: what.split(",")[1] };
      if (/^\s*<svg[\s>]/.test(what)) return { svg: what };
    }
    return null;
  }

  var maker = null;
  function picture() {
    return Promise.resolve(maker ? maker() : null).then(function (made) {
      if (made) return draw(made);
      var best = null;
      var size = 400;
      document.querySelectorAll("svg,canvas").forEach(function (el) {
        if (el.parentElement && el.parentElement.closest("svg")) return;
        var box = el.getBoundingClientRect();
        if (box.width * box.height > size) { best = el; size = box.width * box.height; }
      });
      return best && draw(best);
    });
  }

  // A WebGL canvas forgets its picture after each frame. Keep it, so that a snapshot is not empty.
  var getContext = HTMLCanvasElement.prototype.getContext;
  HTMLCanvasElement.prototype.getContext = function (kind, options) {
    if (/webgl/.test(kind)) options = Object.assign({}, options, { preserveDrawingBuffer: true });
    return getContext.call(this, kind, options);
  };

  // ── the checks ────────────────────────────────────────────────────────────────────────────────

  var pen = document.createElement("canvas").getContext("2d", { willReadFrequently: true });
  function rgba(colour) {
    var m = /^rgba?\(([\d.]+),\s*([\d.]+),\s*([\d.]+)(?:,\s*([\d.]+))?\)$/.exec(colour);
    if (m) return [+m[1], +m[2], +m[3], m[4] === undefined ? 1 : +m[4]];
    pen.clearRect(0, 0, 1, 1);
    pen.fillStyle = "rgba(0,0,0,0)";
    pen.fillStyle = colour;
    pen.fillRect(0, 0, 1, 1);
    var p = pen.getImageData(0, 0, 1, 1).data;
    return [p[0], p[1], p[2], p[3] / 255];
  }
  function alpha(colour) { return rgba(colour)[3]; }
  function light(c) {
    var f = function (v) { v /= 255; return v <= 0.04045 ? v / 12.92 : Math.pow((v + 0.055) / 1.055, 2.4); };
    return 0.2126 * f(c[0]) + 0.7152 * f(c[1]) + 0.0722 * f(c[2]);
  }
  function over(top, under) {
    return [0, 1, 2].map(function (i) { return top[i] * top[3] + under[i] * (1 - top[3]); }).concat(1);
  }

  // What is behind a text: each painted part under its middle, up to one that is opaque.
  function behind(el, box) {
    var layers = [];
    var known = true;
    document.elementsFromPoint(box.left + box.width / 2, box.top + box.height / 2).some(function (under) {
      // The parts of the text itself.
      if (under === el || el.contains(under)) if (under instanceof SVGElement) return false;
      if (under instanceof HTMLCanvasElement || under instanceof HTMLImageElement || under instanceof SVGImageElement) {
        known = false;
        return true;
      }
      var style = getComputedStyle(under);
      if (style.backgroundImage !== "none") { known = false; return true; }
      var paint = under instanceof SVGGeometryElement ? style.fill : style.backgroundColor;
      if (/url\(/.test(paint)) { known = false; return true; }
      if (paint === "none") return false;
      var c = rgba(paint);
      c[3] *= under instanceof SVGElement ? +style.fillOpacity * +style.opacity : +style.opacity;
      if (c[3] > 0) layers.push(c);
      return c[3] > 0.99;
    });
    if (!known) return null;
    var ground = rgba(theme["--color-background-primary"] || "white");
    for (var i = layers.length - 1; i >= 0; i--) ground = over(layers[i], ground);
    return ground;
  }

  function findings() {
    var out = [];
    var texts = [];
    var walker = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
    for (var node; texts.length < 400 && (node = walker.nextNode()); ) {
      var el = node.parentElement;
      if (!node.data.trim() || !el || el.closest("script,style,title,desc,[data-kubiq],[aria-hidden=true]")) continue;
      var style = getComputedStyle(el);
      if (style.visibility !== "visible" || +style.opacity < 0.1) continue;
      var range = document.createRange();
      range.selectNodeContents(node);
      var box = range.getBoundingClientRect();
      if (box.width < 1 || box.height < 1) continue;
      texts.push({ el: el, box: box, style: style, name: "\"" + node.data.trim().replace(/\s+/g, " ").slice(0, 40) + "\"" });
    }
    var add = function (text) { if (out.length < 30 && out.indexOf(text) === -1) out.push(text); };
    var width = document.documentElement.clientWidth;
    texts.forEach(function (text, i) {
      var box = text.box;
      if (box.left < -1 || (box.right > width + 1 && document.documentElement.scrollWidth <= width + 1))
        add("The text " + text.name + " goes out of the page at the side.");
      for (var up = text.el; up && up !== document.body; up = up.parentElement) {
        var style = getComputedStyle(up);
        if (style.overflowX === "visible" && !(up instanceof SVGSVGElement)) continue;
        if (/auto|scroll/.test(style.overflowX + style.overflowY)) break;
        var edge = up.getBoundingClientRect();
        if (box.left < edge.left - 1.5 || box.right > edge.right + 1.5 || box.top < edge.top - box.height / 3 || box.bottom > edge.bottom + box.height / 3) {
          add("The text " + text.name + " is cut off.");
          break;
        }
      }
      for (var j = i + 1; j < texts.length; j++) {
        var other = texts[j];
        var w = Math.min(box.right, other.box.right) - Math.max(box.left, other.box.left);
        var h = Math.min(box.bottom, other.box.bottom) - Math.max(box.top, other.box.top);
        if (w <= 2 || h <= 2) continue;
        var small = Math.min(box.width * box.height, other.box.width * other.box.height);
        if (w * h > small * 0.15) add("The texts " + text.name + " and " + other.name + " overlap.");
      }
      if (box.bottom < 0 || box.top > innerHeight) return;
      var ground = behind(text.el, box);
      if (!ground) return;
      var ink = rgba(text.el instanceof SVGElement ? text.style.fill : text.style.color);
      if (text.el instanceof SVGElement) ink[3] *= +text.style.fillOpacity;
      ink[3] *= +text.style.opacity;
      var a = light(over(ink, ground)), b = light(ground);
      var ratio = (Math.max(a, b) + 0.05) / (Math.min(a, b) + 0.05);
      var large = parseFloat(text.style.fontSize) >= 24;
      if (ratio < (large ? 3 : 4.5)) add("The text " + text.name + " has a low contrast of " + ratio.toFixed(1) + " to 1.");
    });
    return out;
  }

  // ── anchors ───────────────────────────────────────────────────────────────────────────────────

  function textOf(el) {
    return (el.textContent || "").replace(/\s+/g, " ").trim().slice(0, 200);
  }
  function pathOf(el) {
    var parts = [];
    for (; el && el !== document.body && el.parentElement; el = el.parentElement) {
      var same = Array.prototype.filter.call(el.parentElement.children, function (child) { return child.localName === el.localName; });
      parts.unshift(CSS.escape(el.localName) + ":nth-of-type(" + (same.indexOf(el) + 1) + ")");
    }
    return ["body"].concat(parts).join(" > ");
  }
  function at(x, y) {
    var el = document.elementFromPoint(x, y);
    if (!el) return null;
    return el.closest("[data-id]") || el;
  }
  function boxOf(el) {
    var box = el.getBoundingClientRect();
    return { x: box.left, y: box.top, w: box.width, h: box.height };
  }

  // A number in the text can change while the page runs, so it does not count.
  function shape(text) { return String(text || "").replace(/\s+/g, " ").trim().replace(/\d+/g, "#"); }
  function alike(a, b) {
    a = shape(a); b = shape(b);
    if (a === b) return true;
    var words = a.split(" ");
    var others = b.split(" ");
    var same = words.filter(function (word) { return others.indexOf(word) !== -1; }).length;
    return same * 2 >= Math.max(words.length, others.length);
  }

  // The element of a comment, or null. Never a different element: without a sure match the comment
  // is detached.
  function find(anchor) {
    if (anchor.data_id) {
      var named = Array.prototype.filter.call(document.querySelectorAll("[data-id]"), function (el) {
        return el.getAttribute("data-id") === anchor.data_id;
      });
      if (named.length > 1) named = named.filter(function (el) { return shape(textOf(el)) === shape(anchor.text); });
      return named.length === 1 && alike(textOf(named[0]), anchor.text) ? named[0] : null;
    }
    if (!anchor.path) return null;
    var el = null;
    try { el = document.querySelector(anchor.path); } catch (error) { return null; }
    if (!el) return null;
    // A shape without a text is only sure in the revision that the user saw.
    if (!anchor.text) return anchor.current && !textOf(el) ? el : null;
    return shape(textOf(el)) === shape(anchor.text) ? el : null;
  }

  var tracked = [];
  var lastPins = "";
  function track() {
    if (!tracked.length && !lastPins) return;
    var pins = tracked.map(function (anchor) {
      var el = find(anchor);
      if (!el) return { number: anchor.number, detached: true };
      var box = el.getBoundingClientRect();
      return { number: anchor.number, x: Math.round(box.left + anchor.x * box.width), y: Math.round(box.top + anchor.y * box.height) };
    });
    var text = JSON.stringify(pins);
    if (text === lastPins) return;
    lastPins = pins.length ? text : "";
    send("anchor", { pins: pins });
  }

  // ── the messages ──────────────────────────────────────────────────────────────────────────────

  var handlers = {
    scene: function (params) {
      files = params.files || {};
      data = params.data === undefined ? null : params.data;
      paint(params.palette);
      try {
        open(files, function () { document.head.prepend(themeStyle); }, function () { send("drawn"); });
      } catch (error) {
        send("error", { fatal: true, message: words(error).replace(/^TypeError: /, "") });
      }
      setInterval(track, 150);
      addEventListener("scroll", track, true);
      addEventListener("resize", track);
    },
    data: function (params) {
      data = params.data;
      call(dataListeners, data);
    },
    palette: function (params) {
      paint(params.palette);
      call(themeListeners, theme, mode);
    },
    anchor: function (params) {
      if (params.track) { tracked = params.track; lastPins = "?"; track(); return; }
      var el = at(params.x, params.y);
      if (!el) return;
      if (!params.pick) return send("anchor", { hover: boxOf(el) });
      var box = el.getBoundingClientRect();
      var id = el.getAttribute("data-id");
      send("anchor", {
        picked: {
          data_id: id,
          path: id ? null : pathOf(el),
          text: textOf(el),
          x: box.width ? (params.x - box.left) / box.width : 0,
          y: box.height ? (params.y - box.top) / box.height : 0,
        },
      });
    },
    snapshot: function (params) {
      var found = [];
      if (params.look) try { found = findings(); } catch (error) { complain(words(error)); }
      picture().catch(function (error) { complain(words(error)); return null; }).then(function (made) {
        send("snapshot", { id: params.id, picture: made, findings: found });
      });
    },
    ping: function (params) { send("pong", { n: params.n }); },
  };

  addEventListener("message", function (event) {
    if (event.source !== chrome || !event.data || event.data.jsonrpc !== "2.0") return;
    var handler = Object.prototype.hasOwnProperty.call(handlers, event.data.method) && handlers[event.data.method];
    if (handler) handler(event.data.params || {});
  });

  Object.defineProperty(window, "kubiq", {
    value: Object.freeze({
      /** The last values of `canvas_data`. */
      get data() { return data; },
      /** Calls `fn(data)` now, if there is data, and after each change. */
      onData: function (fn) {
        dataListeners.push(fn);
        if (data !== null) call([fn], data);
      },
      /** Tells the canvas agent something, as data. */
      emit: function (name, value) {
        send("event", { name: String(name), value: value === undefined ? null : JSON.parse(JSON.stringify(value)) });
      },
      /** `fn` makes the picture of the page: an svg or canvas element, SVG text, or a PNG data URL. */
      snapshot: function (fn) {
        if (fn) maker = fn;
        else return picture();
      },
      steps: steps,
      /** The CSS variables by name, for a library that takes a colour as a value. */
      theme: theme,
      get mode() { return mode; },
      /** Calls `fn(theme, mode)` after a change of the theme. */
      onTheme: function (fn) { themeListeners.push(fn); },
      /** The text of another file of the canvas. */
      file: function (path) { return files[path]; },
    }),
  });

  send("ready");
})();
