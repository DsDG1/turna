
(function () {
  "use strict";
  var BUDGET = 1000 / 60;
  var MAX_SAMPLES = 240;
  var BASE_MS = 52.82;

  var canvas = document.getElementById("timeline");
  var g = canvas.getContext("2d");
  var beat = document.getElementById("beat");
  var workload = document.getElementById("workload");
  var btnSync = document.getElementById("btnSync");
  var btnAsync = document.getElementById("btnAsync");
  var progFill = document.getElementById("progFill");
  var progPct = document.getElementById("progPct");
  var progLabel = document.getElementById("progLabel");
  var verdict = document.getElementById("verdict");
  var cmpBody = document.getElementById("cmpBody");

  var samples = [];
  var last = performance.now();
  var run = null;
  var results = { sync: null, async: null };
  var asyncMode = "";

  function resize() {
    var dpr = window.devicePixelRatio || 1;
    var rect = canvas.getBoundingClientRect();
    canvas.width = Math.max(320, Math.round(rect.width * dpr));
    canvas.height = Math.round(rect.height * dpr);
    g.setTransform(dpr, 0, 0, dpr, 0, 0);
  }
  window.addEventListener("resize", resize);

  function draw() {
    var w = canvas.width / (window.devicePixelRatio || 1);
    var h = canvas.height / (window.devicePixelRatio || 1);
    g.clearRect(0, 0, w, h);

    var top = 12;
    var bottom = h - 18;
    var scale = (bottom - top) / 60;

    g.strokeStyle = "#1D3541";
    g.lineWidth = 1;
    for (var ms = 0; ms <= 60; ms += 16.7) {
      var y = bottom - ms * scale;
      g.beginPath();
      g.moveTo(0, y);
      g.lineTo(w, y);
      g.stroke();
    }

    var budgetY = bottom - BUDGET * scale;
    g.strokeStyle = "rgba(120,199,184,.65)";
    g.setLineDash([5, 4]);
    g.beginPath();
    g.moveTo(0, budgetY);
    g.lineTo(w, budgetY);
    g.stroke();
    g.setLineDash([]);

    var bw = w / MAX_SAMPLES;
    var startIdx = MAX_SAMPLES - samples.length;
    for (var i = 0; i < samples.length; i++) {
      var dt = samples[i].dt;
      var clipped = Math.min(dt, 60);
      var bh = Math.max(1.5, clipped * scale);
      var color = dt > 33 ? "#EF4444" : (dt > BUDGET ? "#F59E0B" : "#2F7F8E");
      g.fillStyle = color;
      var x = (startIdx + i) * bw;
      g.fillRect(x + 0.5, bottom - bh, Math.max(1, bw - 1.2), bh);
    }

    g.fillStyle = "#5E7C8B";
    g.font = "10px ui-monospace, Consolas, monospace";
    g.fillText("60 ms", 6, top + 10);
    g.fillText("16.7 ms 预算", 6, budgetY - 5);
    g.fillText("0", 6, bottom - 4);
  }

  function updateBeat(now) {
    var rect = beat.parentElement.getBoundingClientRect();
    var span = Math.max(40, rect.width - 24);
    var x = (now / 8) % span;
    beat.style.transform = "translateX(" + x.toFixed(2) + "px)";
    beat.style.opacity = (0.55 + 0.45 * Math.abs(Math.sin(now / 420))).toFixed(3);
  }

  function gapStats(gaps, elapsed) {
    var maxGap = 0;
    var dropped = 0;
    var sum = 0;
    for (var i = 0; i < gaps.length; i++) {
      var dt = gaps[i];
      if (dt > maxGap) maxGap = dt;
      sum += dt;
      var f = Math.round(dt / BUDGET);
      if (f > 1) dropped += f - 1;
    }
    var avg = gaps.length ? sum / gaps.length : 0;
    return {
      frames: gaps.length,
      maxGap: maxGap,
      dropped: dropped,
      fps: avg > 0 ? 1000 / avg : 0,
      elapsed: elapsed
    };
  }

  function renderStats(m) {
    document.getElementById("mFps").textContent = m.fps.toFixed(1);
    document.getElementById("mMax").textContent = m.maxGap.toFixed(1) + " ms";
    document.getElementById("mDrop").textContent = String(m.dropped);
    document.getElementById("mTime").textContent = m.elapsed.toFixed(0) + " ms";
  }

  function renderCompare() {
    var rows = [
      { label: "同步保存（UI 线程）", r: results.sync, bad: true },
      { label: "后台保存（" + (asyncMode || "worker") + "）", r: results.async, bad: false }
    ];
    cmpBody.innerHTML = rows.map(function (row) {
      var r = row.r;
      if (!r) return "<tr><td>" + row.label + "</td><td>—</td><td>—</td><td>—</td><td>—</td></tr>";
      return "<tr" + (row.bad ? " class=\"bad\"" : "") + "><td>" + row.label + "</td><td>" +
        r.elapsed.toFixed(0) + " ms</td><td>" + r.maxGap.toFixed(1) + " ms</td><td>" +
        r.dropped + "</td><td>" + r.fps.toFixed(1) + "</td></tr>";
    }).join("");
  }

  function setProgress(p, label) {
    progFill.style.width = (p * 100).toFixed(2) + "%";
    progPct.textContent = Math.round(p * 100) + "%";
    if (label) progLabel.textContent = label;
  }

  function lock(on) {
    btnSync.disabled = on;
    btnAsync.disabled = on;
    workload.disabled = on;
  }

  function begin(mode) {
    var mult = parseInt(workload.value, 10) || 1;
    var target = BASE_MS * mult;
    lock(true);
    setProgress(0, mode === "sync" ? "同步：主线程忙等中" : "后台：任务进行中");
    run = { mode: mode, start: performance.now(), end: performance.now() + target, target: target, gaps: [] };
    return run;
  }

  function finish(mode, elapsed) {
    if (!run) return;
    var m = gapStats(run.gaps, elapsed);
    results[mode] = m;
    renderStats(m);
    renderCompare();
    setProgress(1, mode === "sync" ? "完成（期间画面完全冻结）" : "完成（画面全程流畅）");
    lock(false);
    if (mode === "sync") {
      verdict.innerHTML = "同步保存：主线程被占用 <b>" + m.elapsed.toFixed(0) +
        " ms</b>，最长一帧 <b>" + m.maxGap.toFixed(0) + " ms</b>，估算掉 <b>" + m.dropped +
        " 帧</b>。心跳停住、进度条从 0 直接跳到 100% —— 这就是把保存放在 UI 线程的代价。";
    } else {
      verdict.innerHTML = "后台保存：同样 <b>" + m.elapsed.toFixed(0) +
        " ms</b> 完成任务，但最长帧只有 <b>" + m.maxGap.toFixed(1) + " ms</b>，平均 <b>" +
        m.fps.toFixed(0) + " fps</b>，掉帧 <b>" + m.dropped + " 帧</b>。进度条能连续推进，用户可以继续滚动和打字。";
    }
    run = null;
  }

  function runSync() {
    var r = begin("sync");
    var started = performance.now();
    setProgress(0, "同步：主线程忙等中（进度条画不出来）");
    while (performance.now() < r.end) { /* 真实阻塞 */ }
    finish("sync", performance.now() - started);
  }

  var WORKER_SRC = [
    "self.onmessage = function (e) {",
    "  var total = e.data.ms;",
    "  var t0 = performance.now();",
    "  var lastSent = 0;",
    "  function chunk() {",
    "    var until = Math.min(performance.now() + 8, t0 + total);",
    "    while (performance.now() < until) {}",
    "    var p = Math.min(1, (performance.now() - t0) / total);",
    "    if (p - lastSent >= 0.01 || p >= 1) { lastSent = p; self.postMessage({ type: \"progress\", p: p }); }",
    "    if (performance.now() < t0 + total) { setTimeout(chunk, 0); }",
    "    else { self.postMessage({ type: \"done\" }); }",
    "  }",
    "  chunk();",
    "};"
  ].join("\n");

  function runAsyncWorker(r, started) {
    var url = URL.createObjectURL(new Blob([WORKER_SRC], { type: "text/javascript" }));
    var worker = new Worker(url);
    asyncMode = "真实 Worker 线程";
    var settled = false;
    var watchdog = setTimeout(function () { fail(); }, r.target * 3 + 1500);
    function fail() {
      if (settled) return;
      settled = true;
      clearTimeout(watchdog);
      try { worker.terminate(); } catch (err) {}
      try { URL.revokeObjectURL(url); } catch (err) {}
      runAsyncChunked(r, started);
    }
    worker.onerror = function () { fail(); };
    worker.onmessage = function (e) {
      var data = e.data || {};
      if (data.type === "progress") {
        setProgress(data.p, "后台：保存管线推进中（规范化 → 校验 → 备份 → 写入）");
      } else if (data.type === "done") {
        if (settled) return;
        settled = true;
        clearTimeout(watchdog);
        try { worker.terminate(); } catch (err) {}
        try { URL.revokeObjectURL(url); } catch (err) {}
        finish("async", performance.now() - started);
      }
    };
    worker.postMessage({ ms: r.target });
  }

  function runAsyncChunked(r, started) {
    asyncMode = "分片让步（file:// 下禁用 Worker）";
    var t0 = performance.now();
    function chunk() {
      var until = Math.min(performance.now() + 4, t0 + r.target);
      while (performance.now() < until) { /* 4 ms 后主动让出 */ }
      var p = Math.min(1, (performance.now() - t0) / r.target);
      setProgress(p, "后台：保存管线推进中（规范化 → 校验 → 备份 → 写入）");
      if (performance.now() < t0 + r.target) setTimeout(chunk, 0);
      else finish("async", performance.now() - started);
    }
    chunk();
  }

  function runAsync() {
    var r = begin("async");
    var started = performance.now();
    var ok = false;
    try {
      runAsyncWorker(r, started);
      ok = true;
    } catch (err) {
      ok = false;
    }
    if (!ok) runAsyncChunked(r, started);
  }

  btnSync.addEventListener("click", function () { if (!run) runSync(); });
  btnAsync.addEventListener("click", function () { if (!run) runAsync(); });

  function frame(now) {
    var dt = now - last;
    last = now;
    samples.push({ t: now, dt: dt });
    if (samples.length > MAX_SAMPLES) samples.shift();
    if (run) {
      run.gaps.push(dt);
      if (now >= run.end + BUDGET) {
        if (run.mode === "sync") finish("sync", run.target);
      }
    }
    draw();
    updateBeat(now);
    requestAnimationFrame(frame);
  }

  resize();
  draw();
  requestAnimationFrame(frame);
})();
