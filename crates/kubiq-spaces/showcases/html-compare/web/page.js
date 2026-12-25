// One page, shown live and as pictures. It does not know which one it is. It measures only itself:
// the time that a picture takes to the screen is not in its numbers.

const $ = (id) => document.getElementById(id);
const median = (list) => [...list].sort((a, b) => a - b)[Math.floor(list.length / 2)] ?? 0;
const ms = (n) => `${n.toFixed(1)} ms`;

// ── motion: the rate of requestAnimationFrame ───────────────────────────────

const canvas = $("wave");
const pen = canvas.getContext("2d");
let frames = 0;
let last = 0;
let count = 0;
let slowest = 0;
let since = performance.now();

function fitCanvas() {
  const scale = devicePixelRatio || 1;
  canvas.width = Math.round(canvas.clientWidth * scale);
  canvas.height = Math.round(canvas.clientHeight * scale);
}
new ResizeObserver(fitCanvas).observe(canvas);

function frame(now) {
  frames += 1;
  count += 1;
  if (last) slowest = Math.max(slowest, now - last);
  last = now;
  const { width: w, height: h } = canvas;
  const { tokens } = space.theme;
  const y = (x, t) => h / 2 + Math.sin(x / w * 9 + t / 420) * h * 0.24 + Math.sin(x / w * 23 - t / 700) * h * 0.1;
  pen.clearRect(0, 0, w, h);
  pen.lineWidth = h / 42;
  pen.strokeStyle = tokens["chart-1"] ?? "currentColor";
  pen.beginPath();
  for (let x = 0; x <= w; x += w / 90) pen.lineTo(x, y(x, now));
  pen.stroke();
  // The dot crosses in 2 seconds. Dropped frames show as gaps in its trail.
  pen.fillStyle = tokens["chart-3"] ?? "currentColor";
  for (let i = 9; i >= 0; i -= 1) {
    const x = ((now - i * 16.7) % 2000) / 2000 * w;
    pen.globalAlpha = 1 - i / 10;
    pen.beginPath();
    pen.arc(x, y(x, now), h / 16, 0, 7);
    pen.fill();
  }
  pen.globalAlpha = 1;
  if (now - since >= 1000) {
    const fps = Math.round(count * 1000 / (now - since));
    $("fps").textContent = `${fps} fps`;
    $("frames").textContent = String(frames);
    $("slow").textContent = `${Math.round(slowest)} ms`;
    space.emit("fps", { fps, slowest });
    since = now;
    count = 0;
    slowest = 0;
  }
  requestAnimationFrame(frame);
}
requestAnimationFrame(frame);

// ── typing ──────────────────────────────────────────────────────────────────

let keys = 0;
let composed = 0;
for (const field of [$("name"), $("note")]) {
  field.addEventListener("input", () => {
    keys += 1;
    $("keys").textContent = `${keys} ${keys === 1 ? "change" : "changes"}`;
    space.emit("typed", { keys, composed });
  });
  field.addEventListener("compositionstart", () => { $("ime").textContent = "The input method is open."; });
  field.addEventListener("compositionend", (e) => {
    composed += 1;
    $("ime").textContent = `The input method gave “${e.data}”.`;
    space.emit("typed", { keys, composed });
  });
}
document.addEventListener("selectionchange", () => {
  const text = String(getSelection());
  if (text && $("note").contains(getSelection().anchorNode)) $("ime").textContent = `${text.length} characters selected.`;
});

// ── click to paint: from the time stamp of the event to the frame after it ───

const paints = [];
function bars(box, values, top) {
  box.replaceChildren(...values.slice(-40).map((v) => {
    const bar = document.createElement("i");
    bar.style.height = `${Math.max(4, Math.min(100, v / top * 100))}%`;
    return bar;
  }));
}
$("target").addEventListener("pointerdown", (event) => {
  const from = event.timeStamp;
  $("target").classList.toggle("on");
  // The message comes after the paint of the frame that shows the change.
  requestAnimationFrame(() => {
    const { port1, port2 } = new MessageChannel();
    port1.onmessage = () => {
      paints.push(performance.now() - from);
      if (paints.length > 40) paints.shift();
      bars($("bars"), paints, 50);
      $("latency").textContent = ms(median(paints));
      space.emit("paint", { median: median(paints), worst: Math.max(...paints), count: paints.length });
    };
    port2.postMessage(0);
  });
});

// ── the bridge ──────────────────────────────────────────────────────────────

let calling = false;
async function ping() {
  if (calling) return;
  calling = true;
  $("ping").disabled = true;
  const trips = [];
  try {
    for (let i = 0; i < 40; i += 1) {
      const from = performance.now();
      await space.call("echo", i);
      trips.push(performance.now() - from);
    }
    bars($("calls"), trips, Math.max(20, ...trips));
    $("trip").textContent = ms(median(trips));
    space.emit("trip", { median: median(trips), worst: Math.max(...trips), count: trips.length });
  } catch (error) {
    $("trip").textContent = "failed";
    console.error(error);
  } finally {
    calling = false;
    $("ping").disabled = false;
  }
}
$("ping").addEventListener("click", ping);
space.on("ping", ping);

// ── pointer ─────────────────────────────────────────────────────────────────

const card = $("card");
const place = { x: 24, y: 24 };
let hold = null;
let moves = 0;
const put = (x, y) => {
  const box = $("pen");
  place.x = Math.max(0, Math.min(box.clientWidth - card.offsetWidth, x));
  place.y = Math.max(0, Math.min(box.clientHeight - card.offsetHeight, y));
  card.style.transform = `translate(${place.x}px, ${place.y}px)`;
};
put(24, 24);
card.addEventListener("pointerdown", (e) => {
  card.setPointerCapture(e.pointerId);
  card.classList.add("held");
  hold = { x: e.clientX - place.x, y: e.clientY - place.y };
  moves = 0;
});
card.addEventListener("pointermove", (e) => {
  if (!hold) return;
  moves += 1;
  put(e.clientX - hold.x, e.clientY - hold.y);
  $("where").textContent = `${Math.round(place.x)}, ${Math.round(place.y)}`;
});
const drop = () => {
  if (!hold) return;
  hold = null;
  card.classList.remove("held");
  $("where").textContent = `${moves} moves`;
  space.emit("drag", { moves });
};
card.addEventListener("pointerup", drop);
card.addEventListener("pointercancel", drop);

// ── list ────────────────────────────────────────────────────────────────────

const WORDS = ["Reaper", "Coordinator", "Hub", "Index", "Watcher", "Tunnel", "Drone", "Bridge"];
$("rows").append(...Array.from({ length: 200 }, (_, i) => {
  const row = document.createElement("li");
  const [no, name, size] = ["span", "b", "em"].map((tag) => document.createElement(tag));
  no.textContent = String(i + 1);
  name.textContent = WORDS[i % WORDS.length];
  name.style.fontWeight = "400";
  size.textContent = `${(i * 37) % 90 + 10} KB`;
  row.append(no, name, size);
  return row;
}));
$("rows").addEventListener("scroll", () => {
  const box = $("rows");
  $("at").textContent = `row ${Math.floor(box.scrollTop / box.firstElementChild.offsetHeight) + 1}`;
}, { passive: true });

space.emit("ready");
ping();
