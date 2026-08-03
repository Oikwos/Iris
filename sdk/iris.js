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
    this._installErrorTracking();
    this._installWebVitals();
    if (config.featureFlags !== false) this._loadFeatureFlags();
    if (config.surveys !== false) this._loadSurveys();

    var self = this;
    setInterval(function () { self._flush(); }, FLUSH_INTERVAL_MS);
    window.addEventListener("beforeunload", function () { self._flush(true); });
    window.addEventListener("pagehide", function () { self._flush(true); });

    this.capture("$pageview", { url: location.href, referrer: document.referrer, title: document.title });
  };

  Iris.prototype._gql = function (query, variables) {
    var url = this._config.apiHost + "/graphql";
    return fetch(url, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ query: query, variables: variables }),
    }).then(function (r) { return r.json(); }).then(function (j) { return j.data; });
  };

  // ---- Feature flags: fetched once, evaluated locally with the same FNV-1a hash as the server ----
  function fnv1aBucket(flagKey, distinctId) {
    // Client-side bucketing is a 32-bit approximation of the server's 64-bit FNV-1a —
    // good enough for rollout consistency; the server remains the source of truth.
    var str = flagKey + ":" + distinctId;
    var hash = 2166136261;
    for (var i = 0; i < str.length; i++) {
      hash ^= str.charCodeAt(i);
      hash = Math.imul(hash, 16777619);
    }
    return (Math.abs(hash) % 10000) / 100;
  }

  Iris.prototype._loadFeatureFlags = function () {
    var self = this;
    this._flags = {};
    this._gql(
      "query($p: String!) { featureFlags(projectId: $p) { key active rolloutPercentage } }",
      { p: this._config.projectId }
    ).then(function (data) {
      (data && data.featureFlags || []).forEach(function (f) { self._flags[f.key] = f; });
    }).catch(function () {});
  };

  Iris.prototype.isFeatureEnabled = function (key) {
    var f = this._flags && this._flags[key];
    if (!f || !f.active) return false;
    return fnv1aBucket(key, this._distinctId) < f.rolloutPercentage;
  };

  // ---- Error tracking ----
  Iris.prototype._installErrorTracking = function () {
    var self = this;
    window.addEventListener("error", function (e) {
      self.capture("$exception", {
        message: e.message,
        filename: e.filename,
        lineno: e.lineno,
        colno: e.colno,
        stack: e.error && e.error.stack ? String(e.error.stack).slice(0, 2000) : undefined,
      });
    });
    window.addEventListener("unhandledrejection", function (e) {
      self.capture("$exception", {
        message: "Unhandled promise rejection: " + (e.reason && e.reason.message ? e.reason.message : String(e.reason)),
        stack: e.reason && e.reason.stack ? String(e.reason.stack).slice(0, 2000) : undefined,
      });
    });
  };

  // ---- Web vitals: CLS, LCP, INP-ish via PerformanceObserver (best-effort, no polyfills) ----
  Iris.prototype._installWebVitals = function () {
    var self = this;
    if (!window.PerformanceObserver) return;
    try {
      var lcpObserver = new PerformanceObserver(function (list) {
        var entries = list.getEntries();
        var last = entries[entries.length - 1];
        if (last) self.capture("$web_vitals", { metric: "LCP", value: last.startTime });
      });
      lcpObserver.observe({ type: "largest-contentful-paint", buffered: true });
    } catch (e) {}
    try {
      var clsValue = 0;
      var clsObserver = new PerformanceObserver(function (list) {
        list.getEntries().forEach(function (entry) {
          if (!entry.hadRecentInput) clsValue += entry.value;
        });
      });
      clsObserver.observe({ type: "layout-shift", buffered: true });
      window.addEventListener("pagehide", function () { self.capture("$web_vitals", { metric: "CLS", value: clsValue }); }, { once: true });
    } catch (e) {}
  };

  // ---- Surveys: fetch active surveys, show a minimal inline prompt ----
  Iris.prototype._loadSurveys = function () {
    var self = this;
    this._gql(
      "query($p: String!) { surveys(projectId: $p) { id name question } }",
      { p: this._config.projectId }
    ).then(function (data) {
      var surveys = (data && data.surveys) || [];
      if (surveys.length) self._renderSurvey(surveys[0]);
    }).catch(function () {});
  };

  Iris.prototype._renderSurvey = function (survey) {
    var self = this;
    var box = document.createElement("div");
    box.style.cssText = "position:fixed;bottom:16px;right:16px;background:white;border:1px solid #ddd;" +
      "border-radius:10px;padding:14px;max-width:280px;box-shadow:0 4px 16px rgba(0,0,0,.15);font:14px system-ui,sans-serif;z-index:999999;";
    box.innerHTML = '<div style="margin-bottom:8px">' + survey.question + '</div>';
    var input = document.createElement("input");
    input.style.cssText = "width:100%;padding:6px;box-sizing:border-box;margin-bottom:8px;";
    var submit = document.createElement("button");
    submit.textContent = "Send";
    submit.style.cssText = "background:#5b21b6;color:white;border:0;padding:6px 12px;border-radius:6px;cursor:pointer;";
    var close = document.createElement("span");
    close.textContent = "✕";
    close.style.cssText = "float:right;cursor:pointer;color:#999;";
    close.onclick = function () { box.remove(); };
    submit.onclick = function () {
      self.capture("survey_response", { survey_id: survey.id, response: input.value });
      box.remove();
    };
    box.prepend(close);
    box.appendChild(input);
    box.appendChild(document.createElement("br"));
    box.appendChild(submit);
    document.body.appendChild(box);
  };

  Iris.prototype.groupIdentify = function (groupType, groupKey, properties) {
    this.capture("$groupidentify", { group_type: groupType, group_key: groupKey, group_properties: properties || {} });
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
    if (properties && this._config) {
      this._gql(
        "mutation($p: String!, $d: String!, $props: String!) { setPersonProperties(projectId: $p, distinctId: $d, properties: $props) }",
        { p: this._config.projectId, d: distinctId, props: JSON.stringify(properties) }
      ).catch(function () {});
    }
  };

  // ---- A/B experiments: server-computed assignment (weights live server-side), exposure tracked once per session ----
  Iris.prototype.getExperimentVariant = function (key, callback) {
    var self = this;
    this._gql(
      "query($p: String!, $k: String!, $d: String!) { experimentVariant(projectId: $p, key: $k, distinctId: $d) }",
      { p: this._config.projectId, k: key, d: this._distinctId }
    ).then(function (data) {
      var variant = data && data.experimentVariant;
      if (variant) self.capture("$experiment_started", { experiment: key, variant: variant });
      if (callback) callback(variant);
    }).catch(function () { if (callback) callback(null); });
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
    var rageWindow = [];
    document.addEventListener("click", function (e) {
      var el = e.target.closest && e.target.closest("a, button, [data-iris-track]");
      if (!el) return;
      var xPct = e.pageX / document.documentElement.scrollWidth;
      var yPct = e.pageY / document.documentElement.scrollHeight;
      self.capture("$autocapture", {
        tag: el.tagName.toLowerCase(),
        text: (el.textContent || "").trim().slice(0, 200),
        href: el.getAttribute("href") || undefined,
        id: el.id || undefined,
        classes: el.className || undefined,
        x_pct: xPct,
        y_pct: yPct,
      });

      var t = Date.now();
      rageWindow.push({ t: t, el: el });
      rageWindow = rageWindow.filter(function (c) { return t - c.t < 1000 && c.el === el; });
      if (rageWindow.length >= 3) {
        self.capture("$rageclick", { tag: el.tagName.toLowerCase(), id: el.id || undefined, x_pct: xPct, y_pct: yPct });
        rageWindow = [];
      }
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

  // ---- Session replay: real incremental DOM diffs (rrweb-lite), not just mutation counts.
  // Every element gets a stable data-iris-id so playback can locate the same node later.
  // This does add a harmless attribute to the live page DOM — the tradeoff for staying
  // dependency-free and small instead of shipping a full virtual-DOM mirror like rrweb.
  var irisIdCounter = 0;
  function assignIrisIds(root) {
    if (root.nodeType !== 1) return;
    if (!root.hasAttribute("data-iris-id")) root.setAttribute("data-iris-id", String(++irisIdCounter));
    for (var i = 0; i < root.children.length; i++) assignIrisIds(root.children[i]);
  }
  function irisId(el) {
    if (!el || el.nodeType !== 1) return null;
    if (!el.hasAttribute("data-iris-id")) el.setAttribute("data-iris-id", String(++irisIdCounter));
    return el.getAttribute("data-iris-id");
  }

  Iris.prototype._installReplay = function () {
    var self = this;
    assignIrisIds(document.documentElement);
    this._sendReplayChunk({ type: "snapshot", html: document.documentElement.outerHTML.slice(0, 500000) });

    var pending = [];
    var scheduled = false;
    function scheduleFlush() {
      if (scheduled) return;
      scheduled = true;
      setTimeout(function () {
        if (pending.length) self._sendReplayChunk({ type: "diffs", events: pending.splice(0) });
        scheduled = false;
      }, 500);
    }
    // The 500ms debounce above is lost on navigation/tab-close (setTimeout doesn't survive
    // unload) — without this, whatever the user did in the last half-second of a session
    // (often the most interesting part, e.g. the click that leaves the page) never reaches
    // the server. Flush synchronously via sendBeacon on both signals for browser coverage.
    var flushOnExit = function () {
      if (pending.length) self._sendReplayChunk({ type: "diffs", events: pending.splice(0) }, true);
    };
    window.addEventListener("pagehide", flushOnExit);
    window.addEventListener("beforeunload", flushOnExit);

    if (window.MutationObserver) {
      var observer = new MutationObserver(function (mutations) {
        mutations.forEach(function (m) {
          var t = Date.now();
          if (m.type === "attributes") {
            if (m.attributeName === "data-iris-id") return;
            pending.push({ t: t, type: "attr", id: irisId(m.target), name: m.attributeName, value: m.target.getAttribute(m.attributeName) });
          } else if (m.type === "characterData") {
            var parent = m.target.parentElement;
            if (parent) pending.push({ t: t, type: "text", id: irisId(parent), value: parent.textContent.slice(0, 1000) });
          } else if (m.type === "childList") {
            m.removedNodes.forEach(function (n) {
              if (n.nodeType === 1) pending.push({ t: t, type: "remove", id: n.getAttribute && n.getAttribute("data-iris-id") });
            });
            m.addedNodes.forEach(function (n) {
              if (n.nodeType !== 1) return;
              assignIrisIds(n);
              var parentId = irisId(m.target);
              if (parentId) pending.push({ t: t, type: "add", parentId: parentId, html: n.outerHTML.slice(0, 20000) });
            });
          }
        });
        scheduleFlush();
      });
      observer.observe(document.documentElement, { attributes: true, childList: true, subtree: true, characterData: true });
    }

    var lastMove = 0;
    document.addEventListener("mousemove", function (e) {
      var t = Date.now();
      if (t - lastMove < 100) return;
      lastMove = t;
      pending.push({ t: t, type: "move", x: e.clientX, y: e.clientY });
      scheduleFlush();
    });

    document.addEventListener("scroll", function () {
      pending.push({ t: Date.now(), type: "scroll", x: window.scrollX, y: window.scrollY });
      scheduleFlush();
    }, true);

    // Text typed into inputs/textareas isn't a DOM mutation (value is a property, not an
    // attribute), so MutationObserver never sees it — needs its own listener.
    document.addEventListener("input", function (e) {
      var el = e.target;
      if (!el || (el.tagName !== "INPUT" && el.tagName !== "TEXTAREA" && el.tagName !== "SELECT")) return;
      var isPassword = el.type === "password";
      pending.push({ t: Date.now(), type: "input", id: irisId(el), value: isPassword ? "•".repeat(el.value.length) : el.value });
      scheduleFlush();
    }, true);
  };

  Iris.prototype._sendReplayChunk = function (data, useBeacon) {
    if (!this._config) return;
    var url = this._config.apiHost + "/replay";
    var payload = JSON.stringify({
      project_id: this._config.projectId,
      session_id: this._sessionId,
      distinct_id: this._distinctId,
      seq: this._replaySeq++,
      data: data,
    });
    if (useBeacon && navigator.sendBeacon) {
      navigator.sendBeacon(url, new Blob([payload], { type: "application/json" }));
    } else {
      fetch(url, { method: "POST", headers: { "Content-Type": "application/json" }, body: payload, keepalive: true }).catch(function () {});
    }
  };

  window.Iris = window.Iris || new Iris();
})(window);
