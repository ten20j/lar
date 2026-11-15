// Lar web UI script (D115, D118, D120). No library. Every page works without it.
// MDN: fetch, DOMParser, Element.replaceWith, Document.hidden, pageshow.
(function () {
  "use strict";
  var busy = false; // a form was submitted: stop replacing until the next page load
  var timer = null;
  var delay = 0; // ms between updates; 0 means updates are off
  var src = {}; // each live region's last server HTML

  // D120: relative times. The server writes the exact local time inside <time>.
  function times() {
    var now = Date.now();
    document.querySelectorAll("time[datetime]:not([data-exact])").forEach(function (el) {
      var t = Date.parse(el.getAttribute("datetime"));
      if (isNaN(t)) return;
      if (el._t === undefined) el._t = el.textContent;
      var s = Math.abs(t - now) / 1000;
      var past = t <= now;
      var text = el._t;
      if (s < 60) text = "just now";
      else if (s < 3600) text = fmt(Math.floor(s / 60) + " min", past);
      else if (s < 86400) text = fmt(Math.floor(s / 3600) + " h", past);
      el.textContent = text;
      el.title = el._t;
    });
  }
  function fmt(n, past) {
    return past ? n + " ago" : "in " + n;
  }

  // D118: updates in place.
  function every(doc) {
    var m = doc.querySelector("main[data-live-every]");
    return m ? Math.max(1, Number(m.getAttribute("data-live-every")) || 5) * 1000 : 0;
  }
  function schedule() {
    if (!timer && delay) timer = setTimeout(tick, delay);
  }
  function tick() {
    timer = null;
    if (busy) return;
    if (document.hidden) return; // visibilitychange restarts us
    fetch(location.href, { credentials: "same-origin", headers: { "X-Lar-Live": "1" } })
      .then(function (r) {
        if (r.redirected) {
          // A login redirect means the session ended: stop. Any other redirect is the next page.
          if (new URL(r.url).pathname.indexOf("/login") !== 0) location.href = r.url;
          return null;
        }
        return r.status === 200 ? r.text() : null;
      })
      .then(function (html) {
        if (html === null || busy) return;
        var doc = new DOMParser().parseFromString(html, "text/html");
        var regions = document.querySelectorAll("[data-live]");
        for (var i = 0; i < regions.length; i++) {
          var old = regions[i];
          var nu = old.id ? doc.getElementById(old.id) : null;
          // A region gone or its data-state changed: the page changed shape, so reload it.
          if (!nu || nu.getAttribute("data-state") !== old.getAttribute("data-state")) {
            location.reload();
            return;
          }
          // Never replace what is in use, or what hasn't changed (a button stays put).
          if (src[old.id] !== nu.outerHTML && !old.contains(document.activeElement)) {
            src[old.id] = nu.outerHTML;
            // Nodes from a parsed same-origin page, never innerHTML (rule 7).
            var fresh = document.importNode(nu, true);
            // Keep each <details> open or closed as the user left it.
            var was = old.querySelectorAll("details"), now = fresh.querySelectorAll("details");
            for (var j = 0; j < was.length && j < now.length; j++) now[j].open = was[j].open;
            old.replaceWith(fresh);
          }
        }
        times();
        delay = every(doc);
        schedule();
      })
      .catch(function () {
        delay = 60000; // network error: back off, and return to normal on the next success
        schedule();
      });
  }

  document.addEventListener("submit", function () {
    busy = true;
  });
  window.addEventListener("pageshow", function (e) {
    if (e.persisted) busy = false;
  });
  document.addEventListener("visibilitychange", function () {
    if (!document.hidden && delay && !busy) {
      clearTimeout(timer);
      timer = null;
      tick();
    }
  });

  document.querySelectorAll("[data-live]").forEach(function (el) {
    src[el.id] = el.outerHTML; // before times() rewrites the <time> text
  });
  times();
  setInterval(times, 30000);
  delay = every(document);
  schedule();
})();
