// A short report about one service. The script sends the facts, and the page sets the type.

const $ = (id) => document.getElementById(id);

function sentence(r) {
  const words = document.createDocumentFragment();
  const state = document.createElement("em");
  state.textContent = r.word;
  const times = r.ms / r.usual;
  words.append(state, r.health === "success"
    ? `. ${r.rate} requests each second go through ${r.pods} pods, and ${r.errors.toFixed(2)} % of them fail.`
    : `. It takes ${times.toFixed(1)} times as long as usual, and ${r.errors.toFixed(1)} % of ${r.rate} requests each second fail.`);
  return words;
}

space.on("report", (r) => {
  document.querySelector("article").hidden = false;
  document.body.className = r.health;
  $("team").textContent = `Team ${r.team}`;
  $("time").textContent = r.time;
  $("name").textContent = r.id;
  $("about").textContent = `${r.about}.`;
  $("ms").textContent = String(r.ms);
  $("usual").textContent = `${r.usual} ms`;
  const top = Math.max(r.usual * 1.6, ...r.history) * 1.05;
  const y = (v) => 88 - v / top * 84;
  document.querySelector("#line polyline").setAttribute("points", r.history.map((v, i) => `${i / (r.history.length - 1) * 400},${y(v)}`).join(" "));
  const usual = document.querySelector("#line line");
  for (const [k, v] of Object.entries({ x1: 0, x2: 400, y1: y(r.usual), y2: y(r.usual) })) usual.setAttribute(k, v);
  $("words").replaceChildren(sentence(r));
  $("needs").replaceChildren(...(r.needs.length ? r.needs : [{ id: "Nothing", ms: null }]).map((n) => {
    const row = document.createElement("tr");
    row.insertCell().textContent = n.id;
    row.insertCell().textContent = n.ms === null ? "" : `${n.ms} ms`;
    return row;
  }));
  $("users").textContent = r.usedBy.length ? r.usedBy.join(", ") : "People, from outside.";
});
space.emit("ready");
