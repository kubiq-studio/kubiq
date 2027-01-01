// app.js — the chart of a notebook, drawn by the mirrored plotly.js.
//
// The page gets the data, the layout and the frames of a figure, and nothing of the notebook that
// runs. The config is Kubiq's own: no server, no button that sends the chart away. The policy of
// the page (`plotly_csp` in `routes.rs`) lets it load from its own address only.
(function () {
  "use strict";

  var root = document.documentElement;
  var chart = document.getElementById("chart");
  var notice = document.getElementById("notice");
  var failure = document.getElementById("failure");
  var post = window.kubiq.post;
  var mounted = false;
  var queued = [];
  var figure = null;
  var vars = {};

  var CONFIG = {
    responsive: true,
    displaylogo: false,
    showLink: false,
    showEditInChartStudio: false,
    showSendToCloud: false,
    plotlyServerURL: "",
    // An address of this page with nothing behind it: the default is on the internet.
    topojsonURL: "vendor/topojson/",
    modeBarButtonsToRemove: ["toImage", "sendDataToCloud", "editInChartStudio"]
  };

  // The colours of the template that `plotly.io` gives a figure with no template of its own.
  var PLAIN = { paper_bgcolor: "white", plot_bgcolor: "#E5ECF6" };

  function fail(error) {
    var message = String((error && error.message) || error);
    failure.textContent = "The chart cannot be drawn: " + message;
    failure.hidden = false;
    chart.hidden = true;
    post({ type: "error", message: "The chart cannot be drawn: " + message });
  }

  function object(value) {
    return value && typeof value === "object" && !Array.isArray(value) ? value : {};
  }

  // Put the window's colours under the figure's own. They go in the template, so a colour that the
  // author set in the layout stays. A template that the author chose stays whole.
  function dress(layout) {
    layout = object(layout);
    var template = object(layout.template);
    var base = object(template.layout);
    var standard = !template.layout ||
      (base.paper_bgcolor === PLAIN.paper_bgcolor && base.plot_bgcolor === PLAIN.plot_bgcolor);
    if (standard) {
      var line = vars["--color-border-primary"];
      var ground = vars["--color-background-primary"];
      var ink = vars["--color-text-primary"];
      base.paper_bgcolor = ground;
      base.plot_bgcolor = ground;
      base.font = Object.assign({}, base.font, { color: ink });
      base.hoverlabel = Object.assign({}, base.hoverlabel, {
        bgcolor: vars["--color-background-secondary"],
        bordercolor: line,
        font: { color: ink }
      });
      base.modebar = {
        bgcolor: "rgba(0,0,0,0)",
        color: vars["--color-text-tertiary"],
        activecolor: vars["--kubiq-accent"]
      };
      // `xaxis` in a template is the default of every x axis of the figure.
      ["xaxis", "yaxis"].forEach(function (name) {
        base[name] = Object.assign({}, base[name], {
          gridcolor: line, linecolor: line, zerolinecolor: line
        });
      });
      base.scene = object(base.scene);
      ["xaxis", "yaxis", "zaxis"].forEach(function (name) {
        base.scene[name] = Object.assign({}, base.scene[name], {
          backgroundcolor: ground, gridcolor: line, linecolor: line, zerolinecolor: line
        });
      });
      base.polar = Object.assign({}, base.polar, { bgcolor: ground });
      ["angularaxis", "radialaxis"].forEach(function (name) {
        base.polar[name] = Object.assign({}, base.polar[name], { gridcolor: line, linecolor: line });
      });
      base.ternary = Object.assign({}, base.ternary, { bgcolor: ground });
      base.geo = Object.assign({}, base.geo, { bgcolor: ground });
      template.layout = base;
      layout.template = template;
    }
    // The chart fills the panel, whatever size the notebook gave it.
    delete layout.width;
    delete layout.height;
    layout.autosize = true;
    // The same value each time keeps the zoom of the user when the colours change.
    layout.uirevision = "kubiq";
    return layout;
  }

  function draw() {
    if (!figure) return;
    // plotly.js writes in what it gets, and the next change of colours starts from the original.
    var copy = JSON.parse(JSON.stringify(figure));
    failure.hidden = true;
    chart.hidden = false;
    Promise.resolve()
      .then(function () {
        // The frames go with the figure: a list, also an empty one, takes the place of the
        // frames that the chart has. `addFrames` keeps the old ones.
        return window.Plotly.react(chart, {
          data: copy.data || [],
          layout: dress(copy.layout),
          config: CONFIG,
          frames: Array.isArray(copy.frames) ? copy.frames : []
        });
      })
      .catch(function (error) {
        // A map has no outlines here, and the notice over the chart says so already.
        if (notice.hidden) fail(error);
      });
  }

  function wear(palette) {
    if (!palette) return;
    vars = palette.vars || {};
    root.dataset.mode = palette.mode === "light" ? "light" : "dark";
    Object.keys(vars).forEach(function (name) {
      root.style.setProperty(name, vars[name]);
    });
  }

  function handle(frame) {
    if (!frame) return;
    if (frame.type === "open") {
      wear(frame.palette);
      figure = frame.figure;
      notice.textContent = frame.notice || "";
      notice.hidden = !frame.notice;
      draw();
    } else if (frame.type === "palette") {
      wear(frame.palette);
      draw();
    }
  }

  window.kubiq.on(function (frame) {
    if (mounted) handle(frame);
    else queued.push(frame);
  });

  // A link that the notebook put in the chart goes nowhere.
  function inert(event) {
    var target = event.target;
    if (target && target.closest && target.closest("a")) {
      event.preventDefault();
      event.stopImmediatePropagation();
    }
  }
  ["click", "auxclick", "dragstart"].forEach(function (name) {
    document.addEventListener(name, inert, true);
  });
  window.open = function () { return null; };

  // Close and search are Kubiq's. The web view gets the chord first, so the page sends it on.
  document.addEventListener("keydown", function (event) {
    if (!(event.metaKey || event.ctrlKey) || event.shiftKey || event.altKey) return;
    if (event.key !== "w" && event.key !== "k") return;
    event.preventDefault();
    event.stopPropagation();
    post({ type: "shortcut", key: event.key });
  }, true);

  fetch("vendor/importmap.json")
    .then(function (answer) {
      if (!answer.ok) throw new Error("the chart library is not in its bundle");
      return answer.json();
    })
    .then(function (map) {
      return new Promise(function (resolve, reject) {
        var script = document.createElement("script");
        script.src = "vendor/" + map.imports.plotly.replace(/^\.\//, "");
        script.onload = resolve;
        script.onerror = function () { reject(new Error("the chart library did not load")); };
        document.head.appendChild(script);
      });
    })
    .then(function () {
      if (!window.Plotly) throw new Error("the chart library did not start");
      mounted = true;
      queued.splice(0).forEach(handle);
      post({ type: "ready" });
    })
    .catch(fail);
})();
