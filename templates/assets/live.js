/* Orbita live blocks. Include with <script src="/_orbita/live.js" defer></script>.
 *
 * A form with data-live-form="name" is sent with fetch instead of a page load, and the element
 * marked data-live="name" is replaced with the one in the answer. Open <details> stay open.
 * The form is sent once: a failure shows data-live-error and leaves the page as it is, it never
 * falls back to a second, native submit. Anything that calls form.requestSubmit() goes through the
 * same path. */
(function () {
  "use strict";
  if (window.__orbitaLive) return;
  window.__orbitaLive = true;

  function block(root, name) {
    var all = root.querySelectorAll("[data-live]");
    for (var i = 0; i < all.length; i++) {
      if (all[i].getAttribute("data-live") === name) return all[i];
    }
    return null;
  }

  function openKeys(el) {
    var keys = [];
    el.querySelectorAll("details").forEach(function (d, i) {
      if (d.open) keys.push(d.id || "#" + i);
    });
    return keys;
  }

  function reopen(el, keys) {
    el.querySelectorAll("details").forEach(function (d, i) {
      if (keys.indexOf(d.id || "#" + i) !== -1) d.open = true;
    });
  }

  function swap(name, html) {
    var tpl = document.createElement("template");
    tpl.innerHTML = html;
    var next = block(tpl.content, name) || tpl.content.firstElementChild;
    var cur = block(document, name);
    if (!next || !cur) throw new Error("no block " + name);
    var keys = openKeys(cur);
    cur.replaceWith(next);
    reopen(next, keys);
    next.dispatchEvent(new CustomEvent("orbita:live", { bubbles: true, detail: { name: name } }));
  }

  function partialUrl(url, name) {
    var u = new URL(url, location.href);
    u.searchParams.set("partial", name);
    return u.toString();
  }

  function fail(form, err) {
    form.classList.remove("is-busy");
    var msg = form.querySelector("[data-live-error]");
    if (msg) msg.hidden = false;
    form.dispatchEvent(new CustomEvent("orbita:live-error", { bubbles: true, detail: err }));
  }

  document.addEventListener("submit", function (ev) {
    var form = ev.target;
    var name = form.getAttribute && form.getAttribute("data-live-form");
    if (!name || ev.defaultPrevented) return;
    ev.preventDefault();
    if (form.classList.contains("is-busy")) return;
    form.classList.add("is-busy");
    var msg = form.querySelector("[data-live-error]");
    if (msg) msg.hidden = true;

    var method = (form.getAttribute("method") || "get").toUpperCase();
    var action = form.getAttribute("action") || location.href;
    var data = new FormData(form, ev.submitter || undefined);
    var init = { method: method, credentials: "same-origin", headers: { "X-Requested-With": "orbita-live" } };
    var url = action;
    if (method === "GET") {
      var u = new URL(action, location.href);
      new URLSearchParams(data).forEach(function (v, k) { u.searchParams.set(k, v); });
      url = partialUrl(u.toString(), name);
    } else {
      init.body = form.enctype === "multipart/form-data" ? data : new URLSearchParams(data);
    }

    fetch(url, init)
      .then(function (res) {
        if (method !== "GET" && res.redirected) {
          return fetch(partialUrl(res.url, name), { credentials: "same-origin" });
        }
        return res;
      })
      .then(function (res) {
        if (!res.ok) throw new Error("status " + res.status);
        return res.text();
      })
      .then(function (html) {
        swap(name, html);
        form.classList.remove("is-busy");
      })
      .catch(function (err) { fail(form, err); });
  });
})();
