/*!
 * Iris SDK — tiny client tracker (no deps).
 * Autocapture (pageviews, clicks, form submits), session replay (DOM mutations),
 * custom events, batched + beacon delivery. Target: < 6kb min+gzip.
 */
(function (window) {
  "use strict";

  var DEFAULT_HOST = "";
  var SESSION_TIMEOUT_MS = 30 * 60 * 1000;
  var FLUSH_INTERVAL_MS = 3000;
  var MAX_BATCH = 20;

  function now() { return new Date().toISOString(); }
  function uuid() {
    return "xxxxxxxx-xxxx-4xxx-yxxx-xxxxxxxxxxxx".replace(/[xy]/g, function (c) {
      var r = (Math.random() * 16) | 0, v = c === "x" ? r : (r & 0x3) | 0x8;
      return v.toString(16);
    });
  }
  function store(key, val) { try { localStorage.setItem(key, val); } catch (e) {} }
  function load(key) { try { return localStorage.getItem(key); } catch (e) { return null; } }
  function sstore(key, val) { try { sessionStorage.setItem(key, val); } catch (e) {} }
  function sload(key) { try { return sessionStorage.getItem(key); } catch (e) { return null; } }

  function Iris() {
    this._queue = [];
    this._replayQueue = [];
    this._replaySeq = 0;
    this._config = null;
  }

  Iris.prototype.init = function (config) {
    config = config || {};
    this._config = {
      apiHost: config.apiHost || DEFAULT_HOST,
      projectId: config.projectId,
      autocapture: config.autocapture !== false,
      sessionReplay: config.sessionReplay === true,
      debug: !!config.debug,
    };

    this._distinctId = load("iris_distinct_id") || this._anonId();
    store("iris_distinct_id", this._distinctId);
    this._ensureSession();

    if (this._config.autocapture) this._installAutocapture();
    if (this._config.sessionReplay) this._installReplay();

    var self = this;
    setInterval(function () { self._flush(); }, FLUSH_INTERVAL_MS);
    window.addEventListener("beforeunload", function () { self._flush(true); });
    window.addEventListener("pagehide", function () { self._flush(true); });

    this.capture("$pageview", { url: location.href, referrer: document.referrer, title: document.title });
  };

  Iris.prototype._anonId = function () { return "anon_" + uuid(); };

  Iris.prototype._ensureSession = function () {
    var sid = sload("iris_session_id");
    var last = parseInt(sload("iris_session_last") || "0", 10);
    var t = Date.now();
    if (!sid || t - last > SESSION_TIMEOUT_MS) {
      sid = uuid();
      this._replaySeq = 0;
    }
    sstore("iris_session_id", sid);
    sstore("iris_session_last", String(t));
    this._sessionId = sid;
  };

  Iris.prototype.identify = function (distinctId, properties) {
    this._distinctId = distinctId;
    store("iris_distinct_id", distinctId);
    this.capture("$identify", properties || {});
  };

  Iris.prototype.capture = function (event, properties) {
    if (!this._config) return;
    this._ensureSession();
    this._queue.push({
      project_id: this._config.projectId,
      distinct_id: this._distinctId,
      session_id: this._sessionId,
      event: event,
      properties: properties || {},
      timestamp: now(),
    });
    if (this._queue.length >= MAX_BATCH) this._flush();
  };

  Iris.prototype._flush = function (useBeacon) {
    if (!this._queue.length) return;
    var batch = this._queue.splice(0, this._queue.length);
    var url = this._config.apiHost + "/batch";
    var payload = JSON.stringify({ batch: batch });
    if (useBeacon && navigator.sendBeacon) {
      navigator.sendBeacon(url, new Blob([payload], { type: "application/json" }));
    } else {
      fetch(url, { method: "POST", headers: { "Content-Type": "application/json" }, body: payload, keepalive: true }).catch(function () {});
    }
  };

  // ---- Autocapture: clicks on interactive elements + SPA pageviews ----
  Iris.prototype._installAutocapture = function () {
    var self = this;
    document.addEventListener("click", function (e) {
      var el = e.target.closest && e.target.closest("a, button, [data-iris-track]");
      if (!el) return;
      self.capture("$autocapture", {
        tag: el.tagName.toLowerCase(),
        text: (el.textContent || "").trim().slice(0, 200),
        href: el.getAttribute("href") || undefined,
        id: el.id || undefined,
        classes: el.className || undefined,
      });
    }, true);

    document.addEventListener("submit", function (e) {
      var el = e.target;
      self.capture("$form_submit", { id: el.id || undefined, action: el.action || undefined });
    }, true);

    var pushState = history.pushState;
    history.pushState = function () {
      pushState.apply(this, arguments);
      self.capture("$pageview", { url: location.href, title: document.title });
    };
    window.addEventListener("popstate", function () {
      self.capture("$pageview", { url: location.href, title: document.title });
    });
  };

  // ---- Lightweight session replay: initial DOM snapshot + throttled mutation/scroll/mouse events ----
  Iris.prototype._installReplay = function () {
    var self = this;
    this._sendReplayChunk({ type: "snapshot", html: document.documentElement.outerHTML.slice(0, 500000) });

    var pending = [];
    var scheduled = false;
    function scheduleFlush() {
      if (scheduled) return;
      scheduled = true;
      setTimeout(function () {
        if (pending.length) {
          self._sendReplayChunk({ type: "mutations", events: pending.splice(0) });
        }
        scheduled = false;
      }, 500);
    }

    if (window.MutationObserver) {
      var observer = new MutationObserver(function (mutations) {
        pending.push({ t: Date.now(), count: mutations.length });
        scheduleFlush();
      });
      observer.observe(document.documentElement, { attributes: true, childList: true, subtree: true, characterData: true });
    }

    var lastMove = 0;
    document.addEventListener("mousemove", function (e) {
      var t = Date.now();
      if (t - lastMove < 100) return;
      lastMove = t;
      pending.push({ t: t, x: e.clientX, y: e.clientY, type: "move" });
      scheduleFlush();
    });

    document.addEventListener("scroll", function () {
      pending.push({ t: Date.now(), x: window.scrollX, y: window.scrollY, type: "scroll" });
      scheduleFlush();
    }, true);
  };

  Iris.prototype._sendReplayChunk = function (data) {
    if (!this._config) return;
    var url = this._config.apiHost + "/replay";
    var payload = JSON.stringify({
      project_id: this._config.projectId,
      session_id: this._sessionId,
      distinct_id: this._distinctId,
      seq: this._replaySeq++,
      data: data,
    });
    fetch(url, { method: "POST", headers: { "Content-Type": "application/json" }, body: payload, keepalive: true }).catch(function () {});
  };

  window.Iris = window.Iris || new Iris();
})(window);
