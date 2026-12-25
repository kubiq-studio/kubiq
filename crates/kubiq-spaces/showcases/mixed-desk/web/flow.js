// The flow: one dot is some requests on their way. WebGL draws the dots. Without WebGL a 2D canvas does.

const { services, links } = space.data;
const at = Object.fromEntries(services.map((s) => [s.id, s]));
const MOST = 1400;
let numbers = { links: {}, health: {} };
let selected = null;

// ── the still parts: lines in SVG, services as buttons ──────────────────────

const svg = document.getElementById("lines");
const paths = Object.fromEntries(links.map((l) => {
  const [a, b] = [at[l.from], at[l.to]];
  const mid = (a.x + b.x) * 500;
  const path = document.createElementNS("http://www.w3.org/2000/svg", "path");
  path.setAttribute("d", `M${a.x * 1000},${a.y * 1000} C${mid},${a.y * 1000} ${mid},${b.y * 1000} ${b.x * 1000},${b.y * 1000}`);
  svg.append(path);
  return [l.id, path];
}));
const buttons = Object.fromEntries(services.map((s) => {
  const button = document.createElement("button");
  button.textContent = s.id;
  button.style.left = `${s.x * 100}%`;
  button.style.top = `${s.y * 100}%`;
  button.addEventListener("click", () => space.emit("pick", s.id));
  document.getElementById("services").append(button);
  return [s.id, button];
}));

function mark() {
  for (const s of services) {
    buttons[s.id].className = `${numbers.health[s.id] ?? ""} ${s.id === selected ? "selected" : ""}`;
    buttons[s.id].setAttribute("aria-pressed", String(s.id === selected));
  }
  for (const l of links) paths[l.id].setAttribute("class", l.from === selected || l.to === selected ? "near" : "");
}

// ── the dots ────────────────────────────────────────────────────────────────

/** A small generator with a fixed seed, so two runs start with the same picture. */
let seed = 7;
const random = () => ((seed = (seed * 16807) % 2147483647) / 2147483647);
const dots = Array.from({ length: MOST }, () => ({ k: random(), off: random() - 0.5, speed: 0.75 + random() * 0.5 }));
const place = new Float32Array(MOST * 2);
const paint = new Float32Array(MOST * 4);
let colours = {};

function readTheme() {
  // A host with no interface, such as `spaces-cli`, has no tokens.
  const rgb = (hex = "#808080") => [1, 3, 5].map((i) => parseInt(hex.slice(i, i + 2), 16) / 255);
  const t = space.theme.tokens;
  colours = { success: rgb(t["chart-1"]), warning: rgb(t.warning), danger: rgb(t.danger) };
}

/** Moves each dot on its line and fills the two lists. Gives the number of dots. */
function step(seconds) {
  let n = 0;
  for (const l of links) {
    const [a, b] = [at[l.from], at[l.to]];
    const health = numbers.health[l.to] ?? "success";
    const colour = colours[health];
    const near = l.from === selected || l.to === selected;
    const alpha = near ? 1 : 0.45;
    // A slow service makes its queue dense and slow.
    const pace = health === "success" ? 0.42 : health === "warning" ? 0.24 : 0.12;
    const count = Math.min(200, Math.round((numbers.links[l.id] ?? 0) / 5));
    for (let i = 0; i < count && n < MOST; i += 1, n += 1) {
      const dot = dots[n];
      dot.k = (dot.k + seconds * pace * dot.speed) % 1;
      const u = 1 - dot.k;
      // The same curve as the line: both handles are half way.
      const mid = (a.x + b.x) / 2;
      const x = u * u * u * a.x + 3 * u * u * dot.k * mid + 3 * u * dot.k * dot.k * mid + dot.k ** 3 * b.x;
      const y = (u * u * u + 3 * u * u * dot.k) * a.y + (3 * u * dot.k * dot.k + dot.k ** 3) * b.y;
      place[n * 2] = x;
      place[n * 2 + 1] = y + dot.off * 0.035;
      paint.set(colour, n * 4);
      paint[n * 4 + 3] = alpha * Math.min(1, dot.k * 8, u * 8);
    }
  }
  return n;
}

const VERTEX = `attribute vec2 place; attribute vec4 paint; uniform float size; varying vec4 colour;
void main() { gl_Position = vec4(place.x * 2.0 - 1.0, 1.0 - place.y * 2.0, 0.0, 1.0); gl_PointSize = size; colour = paint; }`;
const FRAGMENT = `precision mediump float; varying vec4 colour;
void main() { float far = length(gl_PointCoord - 0.5); float a = colour.a * smoothstep(0.5, 0.25, far); gl_FragColor = vec4(colour.rgb * a, a); }`;

function webgl(canvas) {
  const gl = canvas.getContext("webgl", { alpha: true, antialias: false });
  if (!gl) return null;
  const program = gl.createProgram();
  for (const [kind, source] of [[gl.VERTEX_SHADER, VERTEX], [gl.FRAGMENT_SHADER, FRAGMENT]]) {
    const shader = gl.createShader(kind);
    gl.shaderSource(shader, source);
    gl.compileShader(shader);
    gl.attachShader(program, shader);
  }
  gl.linkProgram(program);
  if (!gl.getProgramParameter(program, gl.LINK_STATUS)) return null;
  gl.useProgram(program);
  gl.enable(gl.BLEND);
  gl.blendFunc(gl.ONE, gl.ONE_MINUS_SRC_ALPHA);
  const lists = [["place", place, 2], ["paint", paint, 4]].map(([name, data, size]) => {
    const buffer = gl.createBuffer();
    gl.bindBuffer(gl.ARRAY_BUFFER, buffer);
    gl.bufferData(gl.ARRAY_BUFFER, data.byteLength, gl.DYNAMIC_DRAW);
    const where = gl.getAttribLocation(program, name);
    gl.enableVertexAttribArray(where);
    gl.vertexAttribPointer(where, size, gl.FLOAT, false, 0, 0);
    return [buffer, data];
  });
  const size = gl.getUniformLocation(program, "size");
  return (n, dot) => {
    gl.viewport(0, 0, canvas.width, canvas.height);
    gl.clear(gl.COLOR_BUFFER_BIT);
    gl.uniform1f(size, dot * 2);
    for (const [buffer, data] of lists) {
      gl.bindBuffer(gl.ARRAY_BUFFER, buffer);
      gl.bufferSubData(gl.ARRAY_BUFFER, 0, data);
    }
    gl.drawArrays(gl.POINTS, 0, n);
  };
}

function flat(canvas) {
  const pen = canvas.getContext("2d");
  return (n, dot) => {
    pen.clearRect(0, 0, canvas.width, canvas.height);
    for (let i = 0; i < n; i += 1) {
      const [r, g, b, a] = paint.subarray(i * 4, i * 4 + 4);
      pen.fillStyle = `rgb(${r * 255} ${g * 255} ${b * 255} / ${a})`;
      pen.beginPath();
      pen.arc(place[i * 2] * canvas.width, place[i * 2 + 1] * canvas.height, dot * 0.7, 0, 7);
      pen.fill();
    }
  };
}

let canvas;
let draw;
/** A canvas keeps its first kind of context, so the other kind needs a new canvas. */
function start(wantGl) {
  const fresh = document.createElement("canvas");
  fresh.id = "dots";
  document.getElementById("dots").replaceWith(fresh);
  canvas = fresh;
  const gl = wantGl ? webgl(fresh) : null;
  if (wantGl && !gl) return start(false);
  draw = gl ?? flat(fresh);
  if (gl) fresh.addEventListener("webglcontextlost", (e) => { e.preventDefault(); start(false); });
  const name = gl ? "WebGL" : "2D canvas";
  document.getElementById("by").textContent = name;
  space.emit("drawn-by", name);
  resize();
}
function resize() {
  const scale = devicePixelRatio || 1;
  canvas.width = Math.max(1, Math.round(innerWidth * scale));
  canvas.height = Math.max(1, Math.round(innerHeight * scale));
}
addEventListener("resize", resize);

let last = performance.now();
const still = matchMedia("(prefers-reduced-motion: reduce)");
function frame(now) {
  const seconds = still.matches ? 0 : Math.min(0.1, (now - last) / 1000);
  last = now;
  draw(step(seconds), 3 * (devicePixelRatio || 1));
  requestAnimationFrame(frame);
}

readTheme();
space.onTheme(readTheme);
space.on("numbers", (next) => { numbers = next; mark(); });
space.on("selected", (id) => { selected = id; mark(); });
mark();
start(true);
space.emit("ready");
requestAnimationFrame(frame);
