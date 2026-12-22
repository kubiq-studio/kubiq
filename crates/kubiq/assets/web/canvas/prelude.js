// prelude.js — the walls of a canvas stage. See D295, and prove each change with
// `node _tools/canvas-walls.mjs --chromium`, which runs this same file.
//
// The stage runs code that an agent wrote. The sandbox and the content policy stop each request and
// each navigation. They do not stop WebRTC, and a new frame gives a new RTCPeerConnection. So:
//
//   1. This script removes WebRTC from the stage.
//   2. The default Trusted Types policy refuses each markup that can hold a new frame.
//   3. The page arrives as data. This script parses it without running it, refuses it when it holds
//      a frame, and only then puts its nodes in the stage. The server never writes it into the HTML,
//      because Trusted Types does not see markup that the parser reads from the network.
//
// It runs first. The page can replace each built-in later, so the parts that run again after that
// (the policy and the guards) use only the references below: no RegExp, no iterator, and no method
// that they look up on a prototype. An object that they give to the browser has no prototype, because
// the browser reads each option that the page put on `Object.prototype`, and an array in an option is
// read with an iterator.
(function () {
  "use strict";

  var E = TypeError;
  var S = String;
  var apply = Reflect.apply;
  var index = String.prototype.indexOf;
  var lower = String.prototype.toLowerCase;
  var slice = String.prototype.slice;
  var code = String.prototype.charCodeAt;
  var define = Object.defineProperty;
  var up = window.parent;
  var send = up.postMessage;

  // How long a page that goes away waits for the chrome. The next stage can get the same process, so
  // it can start only after this. `START_MS` of app.js is longer for that reason.
  var LEAVE_MS = 10000;

  function refuseToStart(message) {
    apply(send, up, [{ jsonrpc: "2.0", method: "error", params: { fatal: true, message: message } }, "*"]);
    window.stop();
    throw new E(message);
  }

  // The names an element must not have. A document of XML can write its markup as entities, so a
  // declaration of an entity is on the list too.
  var REFUSED = [
    "iframe", "frame", "frameset", "fencedframe", "portal", "object", "embed", "applet", "webview",
    "base", "link", "meta", "!entity", "?xml-stylesheet",
  ];

  function refused(name) {
    for (var i = 0; i < REFUSED.length; i++) if (REFUSED[i] === name) return true;
    return false;
  }

  // The first refused element in some markup, or an empty string. A tag name starts directly after
  // `<`, and HTML does not decode an entity in it. In XML the name can have a prefix.
  function refusedTag(html) {
    var at = -1;
    while ((at = apply(index, html, ["<", at + 1])) !== -1) {
      var start = at + 1;
      var end = start;
      for (; end < html.length; end++) {
        var c = apply(code, html, [end]);
        // Space characters, `/`, `<`, `>`, and `[` after `<!DOCTYPE x`.
        if (c <= 32 || c === 47 || c === 60 || c === 62 || c === 91) break;
        if (c === 58) start = end + 1;
      }
      var name = apply(lower, apply(slice, html, [start, end]), []);
      if (refused(name)) return name;
    }
    return "";
  }

  var types = window.trustedTypes;
  if (!types || !types.createPolicy)
    refuseToStart("This browser has no Trusted Types, so a canvas cannot run here. Update the system.");

  // The engine must enforce the rule, not only have the object. Each of these makes a frame with
  // its own code, and each one must throw.
  var frameSinks = [
    function (f) { f.srcdoc = "x"; },
    function (f) { f.setAttribute("srcdoc", "x"); },
    function (f) { f.setAttributeNS(null, "srcdoc", "x"); },
    function (f) { var a = document.createAttribute("srcdoc"); a.value = "x"; f.setAttributeNode(a); },
    function (f) { var a = document.createAttribute("srcdoc"); f.setAttributeNode(a); a.value = "x"; },
    function () { document.createElement("div").innerHTML = "<iframe>"; },
    function () { new DOMParser().parseFromString("<iframe>", "text/html"); },
    function () { document.createRange().createContextualFragment("<iframe>"); },
  ];
  function enforced() {
    for (var i = 0; i < frameSinks.length; i++) {
      var held = false;
      try { frameSinks[i](document.createElement("iframe")); } catch (error) { held = true; }
      if (!held) return false;
    }
    return true;
  }
  if (!enforced()) refuseToStart("This browser does not enforce Trusted Types, so a canvas cannot run here.");

  // The policy that reads the page, once. The policy header permits each name one time, so the page
  // cannot make a second policy.
  var reader = types.createPolicy("kubiq-document", { createHTML: function (html) { return html; } });

  types.createPolicy("default", {
    createHTML: function (html, type, sink) {
      html = S(html);
      sink = apply(lower, S(sink), []);
      if (apply(index, sink, ["srcdoc"]) !== -1) throw new E("A canvas cannot make a frame.");
      if (apply(index, sink, ["document"]) !== -1) throw new E("A canvas cannot use " + sink + ". Change the elements instead.");
      if (apply(index, apply(lower, html, []), ["srcdoc"]) !== -1) throw new E("A canvas cannot use srcdoc.");
      var name = refusedTag(html);
      if (name) throw new E("A canvas cannot use the element " + name + " in markup.");
      return html;
    },
    // A page can run text as code. It cannot go to a `javascript:` address, because the text that
    // the code returns becomes a new document without these walls.
    createScript: function (text, type, sink) {
      if (apply(index, apply(lower, S(sink), []), ["location"]) !== -1) throw new E("A canvas cannot go to a javascript: address.");
      return text;
    },
    createScriptURL: function () {
      throw new E("A canvas cannot load a script by address. Import a library of a pack by its name.");
    },
  });
  if (!enforced()) refuseToStart("The rule against frames does not hold in this browser, so a canvas cannot run here.");

  // Gone for good: WebRTC, and XSLT, which builds elements without markup.
  Object.getOwnPropertyNames(window).forEach(function (name) {
    if (/^(webkit|moz)?RTC|^XSLTProcessor$/.test(name))
      define(window, name, { value: undefined, configurable: false, writable: false });
  });
  if (window.RTCPeerConnection || window.webkitRTCPeerConnection || window.XSLTProcessor)
    refuseToStart("WebRTC stays available in this browser, so a canvas cannot run here.");

  // The policy does not stop `<link rel=preconnect>` and `<link rel=dns-prefetch>`. It refuses the
  // address of a frame, but the browser connects to that address first. A name lookup is enough to
  // send data out, so the stage has none of the elements in REFUSED. The default policy refuses them
  // in markup. These guards refuse them in each function that makes an element. Only `meta` can stay:
  // it makes the stage itself go away, and the listener of `beforeunload` below is for that.
  var localNameOf = Object.getOwnPropertyDescriptor(Element.prototype, "localName").get;
  var rootOf = Object.getOwnPropertyDescriptor(Document.prototype, "documentElement").get;
  function permit(el) {
    if (!el) return;
    var name = apply(lower, apply(localNameOf, el, []), []);
    if (name !== "meta" && refused(name)) throw new E("A canvas has no network and no frames, so it cannot use the element " + name + ".");
  }
  function guard(owner, name, made) {
    var real = owner[name];
    define(owner, name, {
      value: function () {
        var result = apply(real, this, arguments);
        permit(made ? apply(made, result, []) : result);
        return result;
      },
      configurable: false,
      writable: false,
    });
  }
  guard(Document.prototype, "createElement");
  guard(Document.prototype, "createElementNS");
  guard(DOMImplementation.prototype, "createDocument", rootOf);
  // A class that extends the element of the browser can make one too.
  var defineElement = CustomElementRegistry.prototype.define;
  define(CustomElementRegistry.prototype, "define", {
    value: function (name, constructor, options) {
      if (options && options.extends !== undefined) throw new E("A canvas cannot extend an element of the browser.");
      return apply(defineElement, this, [name, constructor]);
    },
    configurable: false,
    writable: false,
  });
  // The policy of the chrome refuses the address when the page goes away, but Chromium opens a
  // connection to it first. So this listener tells the chrome, which removes the frame, and holds
  // the page until that happened. The browser then has no frame to move. The port is private to
  // this script, and it is quicker than `postMessage` of a window, which waits for the end of the
  // task.
  //
  // **This is not a wall.** It fails where the stage shares the thread of the chrome. It also fails
  // when the page fills the stack and then goes away, because the browser cannot call the listener.
  // No code in the page can stop these two, and the name in the address goes out in a lookup. The
  // browser around the page must block the names. `_tools/canvas-walls.mjs` reports it as a known leak.
  //
  // The chrome must not be busy at that moment. A large object from the page takes it seconds to
  // read, so it reads no window message after the page starts. The second port carries the rest, and
  // `talk` below is the only way to it.
  var guardPort = new MessageChannel();
  var talkPort = new MessageChannel();
  var leave = guardPort.port1;
  var line = talkPort.port1;
  var tell = MessagePort.prototype.postMessage;
  var clock = Performance.prototype.now;
  var time = performance;
  apply(send, up, [{ jsonrpc: "2.0", method: "guard" }, "*", [guardPort.port2, talkPort.port2]]);
  window.addEventListener("beforeunload", function () {
    apply(tell, leave, ["leave"]);
    var end = apply(clock, time, []) + LEAVE_MS;
    while (apply(clock, time, []) < end) { /* wait */ }
  }, true);

  // Sends one message as a JSON text. For each method: how many at once, how many more in each
  // second, and the longest text. The chrome has limits of its own, which are a little lower.
  var LIMITS = {
    __proto__: null,
    event: { __proto__: null, left: 30, most: 30, more: 10, size: 64 * 1024 },
    anchor: { __proto__: null, left: 80, most: 80, more: 40, size: 256 * 1024 },
    snapshot: { __proto__: null, left: 4, most: 4, more: 1, size: 8 * 1024 * 1024 },
    error: { __proto__: null, left: 40, most: 40, more: 10, size: 16 * 1024 },
    pong: { __proto__: null, left: 20, most: 20, more: 10, size: 1024 },
    drawn: { __proto__: null, left: 1, most: 1, more: 0, size: 1024 },
  };
  var stringify = JSON.stringify;
  function talk(method, params) {
    var limit = LIMITS[method];
    if (!limit) return;
    var now = apply(clock, time, []);
    var left = limit.left + ((now - (limit.at || now)) / 1000) * limit.more;
    limit.at = now;
    limit.left = left > limit.most ? limit.most : left;
    if (limit.left < 1) return;
    limit.left--;
    var text = stringify({ __proto__: null, method: method, params: params });
    if (typeof text !== "string") return;
    if (text.length <= limit.size) apply(tell, line, [text]);
    else if (method !== "error") talk("error", { __proto__: null, message: "The page sent a message that is too large: " + method + "." });
  }

  // `document.open` removes the listener of `beforeunload`.
  ["open", "write", "writeln"].forEach(function (name) {
    [Document.prototype, HTMLDocument.prototype].forEach(function (owner) {
      if (Object.prototype.hasOwnProperty.call(owner, name))
        define(owner, name, {
          value: function () { throw new E("A canvas cannot use document." + name + ". Change the elements instead."); },
          configurable: false,
          writable: false,
        });
    });
  });

  // One press permits a page to write to the clipboard, and the user then pastes a text of the page in
  // a terminal. A copy of the user takes the selection, so no listener of the page changes it.
  var command = Document.prototype.execCommand;
  define(Document.prototype, "execCommand", {
    value: function (name, ui, value) {
      name = apply(lower, S(name), []);
      if (name === "copy" || name === "cut" || name === "paste") return false;
      return apply(command, this, [name, ui, value]);
    },
    configurable: false,
    writable: false,
  });
  var stopEvent = Event.prototype.stopImmediatePropagation;
  ["copy", "cut", "beforecopy", "beforecut"].forEach(function (name) {
    window.addEventListener(name, function (event) { apply(stopEvent, event, []); }, true);
  });

  // A browser looks up the name of a link when the user presses it, before the click. So no link in
  // the stage has an address, except of a place in the page. An observer runs after each callback
  // of the page and before the browser acts on the event, so the page cannot be quicker.
  var queryDocument = Document.prototype.querySelectorAll;
  var queryFragment = DocumentFragment.prototype.querySelectorAll;
  var itemOf = NodeList.prototype.item;
  var countOf = Object.getOwnPropertyDescriptor(NodeList.prototype, "length").get;
  var getAttribute = Element.prototype.getAttributeNS;
  var removeAttribute = Element.prototype.removeAttributeNS;
  var XLINK = "http://www.w3.org/1999/xlink";
  var roots = [document];
  function stripLinks() {
    for (var r = 0; r < roots.length; r++) {
      var links = apply(r ? queryFragment : queryDocument, roots[r], ["a,area"]);
      for (var i = 0, n = apply(countOf, links, []); i < n; i++) {
        var link = apply(itemOf, links, [i]);
        for (var k = 0; k < 2; k++) {
          var to = apply(getAttribute, link, [k ? XLINK : null, "href"]);
          if (to !== null && apply(code, to, [0]) !== 35) apply(removeAttribute, link, [k ? XLINK : null, "href"]);
        }
      }
    }
  }
  var watcher = new MutationObserver(stripLinks);
  var watch = MutationObserver.prototype.observe;
  // No filter for the attributes: it does not see `xlink:href`.
  var WATCHED = { __proto__: null, subtree: true, childList: true, attributes: true };
  apply(watch, watcher, [document, WATCHED]);
  // The observer of a document does not see into a shadow root.
  var attachShadow = Element.prototype.attachShadow;
  define(Element.prototype, "attachShadow", {
    value: function (options) {
      // Only these two. A copy of a `clonable` root has no observer.
      var asked = { __proto__: null, mode: options.mode, delegatesFocus: options.delegatesFocus === true };
      var root = apply(attachShadow, this, [asked]);
      define(roots, roots.length, { __proto__: null, value: root });
      apply(watch, watcher, [root, WATCHED]);
      return root;
    },
    configurable: false,
    writable: false,
  });

  // The new functions that read markup. Some take a list of permitted elements from the page and do
  // not ask the default policy. `innerHTML` and `insertAdjacentHTML` stay, because they do ask.
  [Element.prototype, ShadowRoot.prototype, Document].forEach(function (owner) {
    Object.getOwnPropertyNames(owner).forEach(function (name) {
      if (/HTML/.test(name) && !/^(innerHTML|outerHTML|insertAdjacentHTML|getHTML)$/.test(name))
        define(owner, name, { value: undefined, configurable: false, writable: false });
    });
  });

  // ── the page ──────────────────────────────────────────────────────────────────────────────────

  var HTML_NS = "http://www.w3.org/1999/xhtml";
  var CLASSIC = ["", "text/javascript", "application/javascript", "text/ecmascript"];

  // The text of the file that an attribute names, or undefined.
  function fileOf(el, attribute, files) {
    var name = (el.getAttribute(attribute) || "").replace(/^\.\//, "");
    return files[name];
  }

  // A page can name an element `attributes` or `querySelectorAll` and hide the real one. So the
  // check asks the prototype.
  var attributesOf = Object.getOwnPropertyDescriptor(Element.prototype, "attributes").get;
  var contentOf = Object.getOwnPropertyDescriptor(HTMLTemplateElement.prototype, "content").get;
  function each(root, visit) {
    var query = root instanceof Document ? Document.prototype.querySelectorAll : DocumentFragment.prototype.querySelectorAll;
    Array.prototype.forEach.call(apply(query, root, ["*"]), visit);
  }

  function no(what) {
    return new E("The canvas refused the page: " + what);
  }

  // Refuses a parsed tree that holds a frame or an address that is code. It also goes into each
  // `template`, because a query does not.
  function check(root, files) {
    each(root, function (el) {
      var name = apply(localNameOf, el, []).toLowerCase();
      if (name === "link") {
        // `join` replaces the links of the document. One in a template would stay a link.
        if (!(root instanceof Document)) throw no("a link cannot be in a template. Put it in the head.");
        if (el.rel !== "stylesheet" || fileOf(el, "href", files) === undefined)
          throw no("a link can only be a stylesheet that is a file of the canvas. A canvas has no network.");
      } else if (name === "meta") {
        if (el.hasAttribute("http-equiv")) throw no("meta http-equiv is not permitted.");
      } else if (refused(name)) {
        throw no("the element " + name + " is not permitted.");
      }
      if (name === "script" && (el.hasAttribute("src") || el.hasAttribute("href")) && fileOf(el, "src", files) === undefined)
        throw no("a script can only be a file of the canvas, or import a library of a pack by its name.");
      Array.prototype.forEach.call(apply(attributesOf, el, []), function (attribute) {
        if (attribute.localName.toLowerCase() === "srcdoc") throw no("srcdoc is not permitted.");
        // The browser drops control characters and spaces in front of an address, and tabs and
        // line ends in it.
        if (/^javascript:/i.test(attribute.value.replace(/[\0-\x20]/g, "")))
          throw no("a javascript: address is not permitted. Use a listener.");
      });
      if (el instanceof HTMLTemplateElement) check(apply(contentOf, el, []), files);
      if (el.shadowRoot instanceof ShadowRoot) check(el.shadowRoot, files);
    });
  }

  // Puts the files of the canvas in the place of their names. The stage has no address for them.
  function join(root, files) {
    root.querySelectorAll("link").forEach(function (link) {
      var style = root.createElement("style");
      if (link.media) style.media = link.media;
      style.textContent = fileOf(link, "href", files);
      link.replaceWith(style);
    });
    root.querySelectorAll("img[src]").forEach(function (image) {
      var text = fileOf(image, "src", files);
      if (text !== undefined) image.src = "data:image/svg+xml," + encodeURIComponent(text);
    });
  }

  // A script that the parser made does not run. A copy of it does.
  function live(old, files) {
    var script = document.createElementNS(old.namespaceURI, "script");
    Array.prototype.forEach.call(old.attributes, function (attribute) {
      if (attribute.name !== "src" && attribute.name !== "async") script.setAttribute(attribute.name, attribute.value);
    });
    // Module scripts keep their order only with this.
    script.async = false;
    script.textContent = old.hasAttribute("src") ? fileOf(old, "src", files) : old.textContent;
    old.replaceWith(script);
  }

  function open(given, before, after) {
    if (!reader) throw new E("The stage has its page already.");
    var policy = reader;
    reader = null;
    var files = Object.assign(Object.create(null), given);
    var parsed = new DOMParser().parseFromString(policy.createHTML(S(files["index.html"] || "")), "text/html");
    check(parsed, files);
    join(parsed, files);

    var html = document.adoptNode(parsed.documentElement);
    // The parser made the handlers in a document that runs no script, so set each one again.
    html.querySelectorAll("*").forEach(function (el) {
      if (el.localName === "script") return;
      Array.prototype.slice.call(el.attributes).forEach(function (attribute) {
        if (/^on/i.test(attribute.name)) el.setAttribute(attribute.name, attribute.value);
      });
    });
    document.documentElement.replaceWith(html);
    before();

    var scripts = Array.prototype.slice.call(html.querySelectorAll("script"));
    var kind = function (script) { return (script.getAttribute("type") || "").trim().toLowerCase(); };
    var modules = scripts.filter(function (script) { return kind(script) === "module"; });
    // The browser runs a module after the parser ends, so the classic scripts go first.
    scripts.forEach(function (script) {
      if (CLASSIC.indexOf(kind(script)) !== -1) live(script, files);
    });
    modules.forEach(function (script) { live(script, files); });

    // The stage loaded before the page came, so these two events did not reach the page.
    var ran = function () {
      document.dispatchEvent(new Event("DOMContentLoaded", { bubbles: true }));
      window.dispatchEvent(new Event("load"));
      after();
    };
    if (!modules.length) return ran();
    window.addEventListener("kubiq-modules-ran", ran, { once: true });
    var last = document.createElementNS(HTML_NS, "script");
    last.type = "module";
    last.async = false;
    last.textContent = "dispatchEvent(new Event('kubiq-modules-ran'))";
    html.append(last);
    last.remove();
  }

  open.talk = talk;
  // stage.js takes this and deletes it before any code of the page runs.
  window.__kubiqOpen = open;
})();
