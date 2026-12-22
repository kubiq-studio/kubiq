// watch.js — a worker that sees a hang of the chrome itself.
//
// A browser can run the frame of the stage on the same thread as the chrome. A page in a loop then
// stops app.js too, so nothing there can say it. This worker has a thread of its own. app.js sends it
// a beat each second, and it tells the interface when the beats stop. The interface has to open the
// page again, because the chrome cannot draw its own notice.
"use strict";

var HUNG = 5;
// A browser slows the clock of a page that nobody sees to one beat in a minute.
var HUNG_HIDDEN = 90;

var missed = 0;
var hidden = false;
var hung = false;

// The bridge of this session. The worker has the same address as the page, and so the token.
function post(type) {
  fetch("bridge", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ token: location.pathname.split("/").slice(-2)[0], frame: { type: type } }),
  }).catch(function () { /* the panel is closed */ });
}

onmessage = function (event) {
  missed = 0;
  hidden = event.data.hidden === true;
  if (!hung) return;
  hung = false;
  post("awake");
};

// Counted in ticks and not in time, so a computer that slept is not a hang.
setInterval(function () {
  missed++;
  if (hung || missed <= (hidden ? HUNG_HIDDEN : HUNG)) return;
  hung = true;
  post("hung");
}, 1000);
