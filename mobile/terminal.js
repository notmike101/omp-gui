"use strict";

(() => {
  const surface = $("terminal-surface");
  const status = $("terminal-status");
  const target = $("terminal-target");
  const select = $("terminal-list");
  const shellPicker = $("terminal-shell");
  const line = $("terminal-line");
  const base = "/v1/terminals";
  let shell, assets, rows = [], reading = false, readTimer, resizeTimer;
  const terminalPath = (id) => `${base}/${encode(id)}`;
  const visible = () => state.view === "terminal" && has("terminal");
  const allowed = (row) => Boolean(row && (row.shell !== "omp-login" || has("admin")));

  function selectedOmpModel() {
    const active = state.active;
    if (!supports("terminal-model") || !hasExecutionRoot(active) || active.archived ||
        active.workspace_id !== state.workspace || active.root_id !== state.root) return undefined;
    const model = active.model;
    if (model?.provider && model?.id) return `${model.provider}/${model.id}`;
    if (typeof model === "string" && model.includes("/")) return model;
  }

  function loadAsset(tag, attribute, url) {
    return new Promise((resolve, reject) => {
      const element = document.createElement(tag);
      element[attribute] = url;
      if (tag === "link") element.rel = "stylesheet";
      element.onload = resolve;
      element.onerror = () => {
        element.remove();
        reject(new Error("Could not load the terminal renderer."));
      };
      document.head.append(element);
    });
  }

  function renderer() {
    assets ||= Promise.all([
      loadAsset("link", "href", "/vendor/xterm.css"),
      loadAsset("script", "src", "/vendor/xterm.js"),
      loadAsset("script", "src", "/vendor/addon-fit.js"),
    ]).catch((error) => {
      assets = null;
      throw error;
    });
    return assets;
  }

  function reset() {
    if (shell) {
      clearTimeout(shell.inputTimer);
      shell.term.dispose();
    }
    clearTimeout(resizeTimer);
    clearTimeout(readTimer);
    shell = null;
    rows = [];
    select.replaceChildren();
    surface.replaceChildren();
    line.value = "";
    status.textContent = "";
    render();
  }

  function redactProviderLogin() {
    if (shell?.kind === "omp-login") reset();
    else {
      for (const row of rows) {
        if (row.shell === "omp-login") [...select.options].find((option) => option.value === row.id)?.remove();
      }
      rows = rows.filter(allowed);
    }
    if (visible()) run(load);
  }

  function render() {
    const selectedRoot = root();
    $("terminal-form").hidden = !selectedRoot;
    if (selectedRoot) {
      const environment = selectedRoot.environment || "windows";
      const isWsl = environment.startsWith("wsl:");
      $("terminal-start-target").textContent = `Start in ${environment} · ${selectedRoot.path}`;
      shellPicker.options[0].value = isWsl ? "wsl" : "powershell";
      shellPicker.options[0].textContent = isWsl ? "WSL shell" : "PowerShell";
    }
    const model = selectedOmpModel();
    shellPicker.options[1].textContent = model ? `OMP CLI · ${model}` : "OMP CLI";
    target.hidden = !shell;
    target.textContent = shell?.target || "";
    $("terminal-actions").hidden = !shell || shell.removed;
    $("terminal-line-form").hidden = !shell || shell.closed || shell.stopping;
    if (!shell || shell.closed) line.value = "";
    $("terminal-close").textContent = shell?.closed ? "Remove terminal" : "Stop terminal";
    $("terminal-close").hidden = !(shell?.closed || supports("terminal-terminate") && !shell?.stopping);
    for (const key of document.querySelectorAll("[data-key]")) key.hidden = Boolean(shell?.closed || shell?.stopping);
  }

  async function load() {
    const device = state.device;
    await renderer();
    const result = await api(base);
    if (state.device !== device || !visible()) return;
    rows = result.filter(allowed);
    options(select, [["", "Select a terminal"], ...rows.map((row) =>
      [row.id, `${terminalIdentity(row)} · ${row.id.slice(0, 4)}`])], shell?.id, "");
    render();
    if (!shell) status.textContent = root() ? "Open a terminal in this root or select an existing terminal." : "Select an existing terminal.";
    if (shell && !shell.closed) {
      resize();
      read();
    }
  }

  async function open(id) {
    await load();
    if (!visible() || !rows.some((row) => row.id === id)) return;
    select.value = id;
    await connect(id);
  }

  async function connect(id) {
    if (!id) {
      if (shell) {
        clearTimeout(shell.inputTimer);
        shell.term.dispose();
        shell = null;
      }
      status.textContent = "Select a terminal.";
      render();
      return;
    }
    if (shell?.id === id) return;
    line.value = "";
    if (shell) {
      clearTimeout(shell.inputTimer);
      shell.term.dispose();
    }
    await renderer();
    const row = rows.find((record) => record.id === id);
    if (!visible() || select.value !== id || !allowed(row)) return;
    const term = new globalThis.Terminal({
      convertEol: false, cursorBlink: true, fontSize: 14,
      scrollback: 2500, screenReaderMode: true,
      theme: {background: "#11181e", foreground: "#eaf0f5"},
    });
    const fit = new globalThis.FitAddon.FitAddon();
    const current = {id, kind: row.shell, target: `${terminalIdentity(row)} · ${id.slice(0, 4)}`, term, fit, cursor: 0,
      queue: [], tail: Promise.resolve(), closed: false};
    shell = current;
    term.loadAddon(fit);
    term.open(surface);
    term.onData((text) => input(current, {text}));
    term.onBinary((data) => input(current, {bytes: Array.from(data, (byte) => byte.charCodeAt(0))}));
    status.textContent = row.session_id ? "Same saved history. Exit OMP, then remove this terminal to reattach." : "";
    render();
    resize();
    read();
  }

  async function read() {
    clearTimeout(readTimer);
    const current = shell;
    if (reading || !current || current.closed || !visible()) return;
    reading = true;
    try {
      const page = await api(`${terminalPath(current.id)}?after=${current.cursor}`);
      if (shell !== current || current.closed) return;
      if (page.gap) {
        current.term.reset();
        status.textContent = "Some terminal output expired before it could be displayed.";
      }
      if (page.bytes.length) current.term.write(Uint8Array.from(page.bytes));
      current.cursor = page.cursor;
      if (page.closed && page.exit_code != null) {
        current.closed = true;
        current.term.options.disableStdin = true;
        status.textContent = page.exit_code == null ? "Terminal closed." : `Terminal exited (${page.exit_code}).`;
        render();
      }
    } catch (error) {
      if (shell !== current || current.closed) return;
      if (error.status === 401) showPair("This device’s access expired or was revoked.");
      else if (error.status === 403 && current.kind === "omp-login") redactProviderLogin();
      else {
        status.textContent = error.message;
        if (error.status === 404 || error.status === 410) {
          current.closed = true;
          current.term.options.disableStdin = true;
          render();
        }
      }
    } finally {
      reading = false;
      if (shell && !shell.closed && visible()) readTimer = window.setTimeout(read, document.hidden ? 1500 : 250);
    }
  }

  function input(current, payload) {
    if (shell !== current || current.closed || current.stopping || !visible()) return;
    if (payload.text?.length > 4096) {
      const bytes = new TextEncoder().encode(payload.text);
      for (let index = 0; index < bytes.length; index += 16384) {
        input(current, {bytes: Array.from(bytes.subarray(index, index + 16384))});
      }
      return;
    }
    const last = current.queue.at(-1);
    if (payload.text && last?.text && last.text.length + payload.text.length <= 4096) last.text += payload.text;
    else current.queue.push(payload);
    if (current.inputTimer != null) return;
    current.inputTimer = window.setTimeout(() => {
      current.inputTimer = null;
      const batch = current.queue.splice(0);
      current.tail = current.tail.then(async () => {
        for (const item of batch) {
          if (shell !== current || current.closed || current.stopping) return;
          await api(`${terminalPath(current.id)}/input`, "POST", item);
        }
      }).catch((error) => {
        if (shell !== current) return;
        if (error.status === 401) showPair("This device’s access expired or was revoked.");
        else status.textContent = `Terminal input failed: ${error.message}`;
      });
    }, 35);
  }

  function resize() {
    clearTimeout(resizeTimer);
    const current = shell;
    if (!current || current.closed || !visible()) return;
    current.fit.fit();
    resizeTimer = window.setTimeout(() => {
      current.resizeTail = (current.resizeTail || Promise.resolve()).then(async () => {
        if (shell !== current || current.closed || current.stopping || !visible() || !surface.clientWidth) return;
        const {cols, rows} = current.term;
        if (current.size === `${cols}x${rows}`) return;
        await api(`${terminalPath(current.id)}/resize`, "POST", {cols, rows});
        current.size = `${cols}x${rows}`;
      }).catch((error) => {
        if (shell !== current || current.closed) return;
        if (error.status === 401) showPair("This device’s access expired or was revoked.");
        else status.textContent = `Terminal resize failed: ${error.message}`;
      });
    }, 150);
  }

  new ResizeObserver(resize).observe(surface);
  onForm("terminal-form", async () => {
    const created = await api(base, "POST", {
      id: crypto.randomUUID(), workspace_id: state.workspace, root_id: state.root,
      shell: shellPicker.value, cols: 80, rows: 24,
      model: shellPicker.value === "omp" ? selectedOmpModel() : undefined,
    });
    await open(created.id);
  });
  function sendTerminalText(suffix) {
    if (!shell || shell.closed || shell.stopping || !visible() || !(line.value || suffix)) return;
    input(shell, {text: line.value + suffix});
    line.value = "";
  }
  onForm("terminal-line-form", () => sendTerminalText("\r"));
  $("terminal-send-text").addEventListener("click", () => sendTerminalText(""));
  select.addEventListener("change", () => run(() => connect(select.value)));
  $("terminal-refresh").addEventListener("click", () => run(load, $("terminal-refresh")));
  $("terminal-close").addEventListener("click", () => run(async () => {
    const current = shell;
    if (!current || current.removed || current.stopping && !current.closed) return;
    if (!current.closed) {
      if (!supports("terminal-terminate") || !window.confirm(`Stop this terminal process?\n\n${current.target}\n\nOutput stays available until you remove the terminal.`)) return;
      current.stopping = true;
      current.term.options.disableStdin = true;
      status.textContent = "Stopping…";
      render();
      try {
        await api(`${terminalPath(current.id)}/terminate`, "POST", {confirmed:true});
      } catch (error) {
        if (shell === current && !current.closed) {
          current.stopping = false;
          current.term.options.disableStdin = false;
          status.textContent = "";
          render();
        }
        throw error;
      }
      return;
    }
    await api(terminalPath(current.id), "DELETE");
    if (shell !== current) return;
    current.closed = true;
    current.removed = true;
    current.term.options.disableStdin = true;
    status.textContent = "Terminal removed.";
    render();
    await load();
  }, $("terminal-close")));
  for (const key of document.querySelectorAll("[data-key]")) {
    key.addEventListener("click", () => {
      if (!shell || shell.closed) return;
      const prefix = shell.term.modes.applicationCursorKeysMode ? "\x1bO" : "\x1b[";
      const keys = {escape: "\x1b", tab: "\t", interrupt: "\x03", up: prefix + "A", down: prefix + "B"};
      input(shell, {text: keys[key.dataset.key]});
      shell.term.focus();
    });
  }
  terminalView = {load, render, reset, open, redactProviderLogin};
})();
