"use strict";

const $ = (id) => document.getElementById(id);
const tabs = [...document.querySelectorAll("[data-view]")];
const state = {
  device: null, workspaces: [], sessions: [], active: null,
  workspace: "", root: "", view: "session", fileStack: [],
  projectRead: 0, pairPoll: 0, capabilities: null, engineBusy: false, environments: [],
  adminEpoch: 0, engineRead: 0, engineResult: null, engineChange: null, engineChangeRead: 0,
  shutdownRead: 0, shutdownPreview: null, shutdownBusy: false,
  providerRead: 0, providerBusy: false, providerCatalog: null, providerAccountsRead: 0, providerAccountRoot: null,
  providerDiscoveryRoot: null,
  review: null, fileReview: null, reviewBusy: false, searchRead: 0,
  worktreeRequests: new Map(), drafts: new Map(), forks: new Map(),
  refreshRead: 0, workspaceEdit: null, historyRead: 0, managementRead: 0, resourceRead: 0,
  openedResource: null, availableSettings: {}, managementRows: null, managementPage: 0,
  managementBusy: false, releaseRead: 0, previewFile: "",
};
let terminalView;
let invitation = new URLSearchParams(location.hash.slice(1)).get("pair");
if (invitation !== null) history.replaceState(null, "", location.pathname + location.search);
const pairPath = "/v1/remote/pairing";
const navigationKey = "omp-gui.tab-navigation";
const elem = (tag, value = "") => {
  const element = document.createElement(tag);
  element.textContent = value;
  return element;
};
const button = (label, click) => {
  const element = elem("button", label);
  element.type = "button";
  element.addEventListener("click", () => run(click, element));
  return element;
};
const has = (scope) => state.device?.scopes.includes(scope);
const supports = (capability) => !state.capabilities || state.capabilities.includes(capability);
const canViewHistory = (active) => active?.attached && has("view") && supports("view-history");
const hasSavedHistory = (active) => active?.hasSavedHistory ?? Boolean(active?.omp_file);
const executionBlock = (active) => active?.execution_block || (active?.root_registered === false ? "root_removed" : null);
const hasExecutionRoot = (active) => active && !executionBlock(active);
const canViewSavedHistory = (active) => active?.attached === false && hasSavedHistory(active) &&
  has("view") && supports("saved-history");
const encode = encodeURIComponent;
const imageTypes = ["image/png", "image/jpeg", "image/gif", "image/webp"];
const maxImageBytes = 680 * 1024;
const maxImages = 4;
const maxActionBytes = 1024 * 1024 - 512;
const workspace = () => state.workspaces.find(({id}) => id === state.workspace);
const historicalRoot = () => ["root_relocated", "root_removed"].includes(executionBlock(state.active));
const root = () => historicalRoot() ? undefined : workspace()?.roots.find(({id}) => id === state.root);
function terminalIdentity(record) {
  const registered = state.workspaces.find(({id}) => id === record.workspace_id)
    ?.roots.find(({id}) => id === record.root_id);
  const environment = record.environment || registered?.environment || "Environment unavailable";
  const shell = record.shell === "omp-login" ? "Provider sign-in" : record.session_id ? "OMP · Saved history" :
    record.shell === "omp" ? "OMP CLI" : record.shell === "wsl" || environment.startsWith("wsl:") ? "WSL shell" : "PowerShell";
  return [shell, environment, record.cwd, record.provider, record.model && `Requested model ${record.model}`].filter(Boolean).join(" · ");
}
const usesDirectory = (session, environment, path) => {
  if (session.archived || (session.environment || "windows") !== environment) return false;
  const cwd = session.cwd || "";
  return environment === "windows" ? cwd.toLowerCase() === path.toLowerCase() : cwd === path;
};
const workspacePath = (id) => `/v1/workspaces/${encode(id)}`;
const sessionPath = (id) => `/v1/sessions/${encode(id)}`;
const rootPath = () => `/v1/workspaces/${encode(state.workspace)}/roots/${encode(state.root)}`;

class HttpError extends Error {
  constructor(status, message) {
    super(message);
    this.status = status;
  }
}

async function api(path, method = "GET", body, timeout = 15000) {
  const response = await fetch(path, {
    method, credentials: "same-origin", cache: "no-store", redirect: "error",
    headers: body === undefined ? {Accept: "application/json"} :
      {Accept: "application/json", "Content-Type": "application/json"},
    body: body === undefined ? undefined : JSON.stringify(body),
    signal: AbortSignal.timeout(timeout),
  });
  if (response.status === 204) return;
  const payload = await response.json().catch(() => null);
  if (!response.ok) {
    throw new HttpError(response.status, payload?.error || `Host returned HTTP ${response.status}`);
  }
  if (payload === null) throw new Error("The host returned an invalid response.");
  return payload;
}

function notice(message = "") {
  $("notice").hidden = !message;
  $("notice").textContent = message;
}

async function run(work, control) {
  if (control) control.disabled = true;
  try {
    notice();
    await work();
  } catch (error) {
    if (error.status === 401 && state.device) showPair("This device’s access expired or was revoked.");
    else notice(error.message);
  } finally {
    if (control) control.disabled = false;
  }
}

function onForm(id, work) {
  const form = $(id);
  form.addEventListener("submit", (event) => {
    event.preventDefault();
    const control = event.submitter || form.querySelector('[type="submit"]');
    if (!control.disabled) run(work, control);
  });
}

function clearNavigation() {
  try { sessionStorage.removeItem(navigationKey); } catch {}
}

function saveNavigation() {
  if (!has("view") || !state.device.id) return;
  try {
    sessionStorage.setItem(navigationKey, JSON.stringify({device: state.device.id,
      workspace: state.workspace, root: state.root, session: state.active?.id, view: state.view}));
  } catch {}
}

function readNavigation(device) {
  try {
    const saved = JSON.parse(sessionStorage.getItem(navigationKey));
    if (device.id && saved?.device === device.id) return saved;
    clearNavigation();
  } catch { clearNavigation(); }
}

function showPair(message = "", keepNavigation = false) {
  if (!keepNavigation) clearNavigation();
  resetSubagentPanel();
  $("navigation-toggle").setAttribute("aria-expanded", "true");
  renderSessionStats();
  setStatus("session-context");
  state.device = state.active = null;
  state.capabilities = null;
  state.workspaces = [];
  state.sessions = [];
  state.environments = [];
  state.workspace = state.root = "";
  state.fileStack = [];
  resetReview();
  resetFileSearch();
  resetFilePath();
  state.worktreeRequests.clear();
  for (const draft of state.drafts.values()) clearTimeout(draft.timer);
  state.drafts.clear();
  state.forks.clear();
  state.refreshRead++;
  $("session-search").value = "";
  resetWorkspaceEdit();
  resetRootHistory();
  resetSessionHistory();
  resetAdminPanels();
  renderQueue();
  renderDraft();
  state.projectRead++;
  state.pairPoll++;
  terminalView?.reset();
  $("workbench").hidden = $("sign-out").hidden = true;
  renderMessages($("messages"), []);
  showCommandOutput();
  setStatus("mcp-check-result");
  $("mcp-reauth-copy").hidden = true;
  for (const id of ["events", "extensions", "commands", "models", "sessions",
    "workspace", "root", "context-roots", "new-session-target", "file-entries", "file-text", "file-path",
    "branch", "git-status", "diff", "staged", "engine-details", "worktree-list"]) $(id).replaceChildren();
  for (const id of ["session-form", "workspace-form", "composer", "rename-form", "model-form",
    "thinking-form", "metadata-form", "mcp-check-form"]) $(id).reset();
  $("session-metadata").open = false;
  $("connection").textContent = "Unpaired";
  $("pair").hidden = $("pair-form").hidden = false;
  $("challenge").hidden = true;
  $("pair-code").textContent = $("pair-status").textContent = "";
  notice(message);
}

async function watchPair(pairing, generation) {
  if (generation !== state.pairPoll) return;
  if (pairing.status === "denied") {
    showPair("The desktop denied this request.");
    return;
  }
  $("pair-form").hidden = true;
  $("challenge").hidden = false;
  $("pair-code").textContent = pairing.code;
  $("pair-status").textContent =
    `On the host PC, approve “${pairing.name}” using this code. Expires in ${pairing.expires_in}s.`;
  if (pairing.status === "approved") {
    await openDevice(await api(`${pairPath}/claim`, "POST"));
    return;
  }
  window.setTimeout(async () => {
    if (generation !== state.pairPoll) return;
    try {
      await watchPair(await api(pairPath), generation);
    } catch (error) {
      if (generation !== state.pairPoll) return;
      showPair(error.status === 404 ? "Pairing expired. Request a new code." : error.message);
    }
  }, 1800);
}

async function openDevice(device) {
  state.pairPoll++;
  state.device = device;
  const saved = readNavigation(device);
  window.setTimeout(() => checkDevice(device), 5000);
  $("pair").hidden = true;
  $("pair-code").textContent = $("pair-status").textContent = "";
  $("workbench").hidden = $("sign-out").hidden = false;
  $("connection").textContent = `${device.name} · ${location.host}`;
  state.view = "session";
  renderNavigation();
  renderSession();
  await loadDeviceWorkspace(device);
  if (state.device !== device) return;
  if (!has("view")) return clearNavigation();
  if (!saved) return;
  const owner = state.workspaces.find(({id}) => id === saved.workspace);
  if (!owner) return clearNavigation();
  const session = state.sessions.find((row) => row.id === saved.session &&
    row.workspace_id === owner.id && row.root_id === saved.root);
  const selectedRoot = owner.roots.find(({id}) => id === saved.root);
  selectRoot(owner.id, session?.root_id || selectedRoot?.id || owner.roots[0]?.id || "", false);
  if (session) selectSession(session, false);
  if (tabs.some(({dataset}) => dataset.view === saved.view)) await run(() => showView(saved.view));
}

async function loadDeviceWorkspace(device) {
  if (!has("view")) {
    $("engine").textContent = "Workspace and session lists require View access.";
    renderNavigation();
    return;
  }
  const hello = await api("/v1/hello");
  if (hello.version !== 1) throw new Error("This workbench requires host protocol v1.");
  if (state.device !== device || !has("view")) return;
  state.capabilities = hello.capabilities;
  $("engine").textContent = hello.engine?.error || (hello.engine?.version ?
    `OMP ${hello.engine.version}` : "OMP host connected");
  if (has("create_workspaces")) {
    api("/v1/environments").then((environments) => {
      if (state.device !== device) return;
      state.environments = environments.wsl || [];
      renderEnvironment();
    }).catch(() => {});
  }
  await refresh();
}

async function checkDevice(device) {
  if (state.device !== device) return;
  try {
    const current = await api("/v1/remote/me");
    if (state.device !== device) return;
    if (device.id && current.id !== device.id) {
      showPair();
      await openDevice(current);
      return;
    }
    const previous = new Set(device.scopes);
    if (current.scopes.length !== previous.size || current.scopes.some((scope) => !previous.has(scope))) {
      device.scopes.splice(0, device.scopes.length, ...current.scopes);
      if (previous.has("admin") && !has("admin")) {
        resetAdminPanels();
        terminalView?.redactProviderLogin();
      }
      if (previous.has("terminal") && !has("terminal")) {
        terminalView?.reset();
        resetTrustedControls();
      }
      if (previous.has("review") && !has("review")) {
        state.projectRead++;
        resetReview();
        $("worktree-list").replaceChildren();
      } else if (state.review) {
        renderReview(state.review);
      }
      if (previous.has("files") && !has("files")) {
        state.projectRead++;
        state.fileStack = [];
        resetFileEditor();
        resetFilePath();
        resetFileSearch();
        for (const id of ["file-entries", "file-text", "file-path"]) $(id).replaceChildren();
      }
      if (previous.has("view") && !has("view")) {
        clearNavigation();
        state.refreshRead++;
        state.workspaces = state.sessions = [];
        selectRoot("", "", false);
        for (const draft of state.drafts.values()) clearTimeout(draft.timer);
        state.drafts.clear();
        $("engine").textContent = "Workspace and session lists require View access.";
      } else if (!previous.has("view") && has("view")) {
        await loadDeviceWorkspace(device);
      }
      renderNavigation();
      renderSession();
    }
    if (state.view === "engine" && await refreshEngineChange()) await loadEngine();
  } catch (error) {
    if (state.device === device && error.status === 401) showPair("This device’s access expired or was revoked.");
  }
  if (state.device === device) window.setTimeout(() => checkDevice(device), 5000);
}

function options(select, rows, chosen, empty) {
  select.replaceChildren(...rows.map(([id, label]) => new Option(label, id)));
  if (!rows.length && empty) select.add(new Option(empty, ""));
  if (rows.some(([id]) => id === chosen)) select.value = chosen;
}

async function refresh() {
  if (!has("view")) return;
  const device = state.device;
  const request = ++state.refreshRead;
  const [workspaces, sessions] = await Promise.all([
    supports("workspaces") ? api("/v1/workspaces") : [],
    supports("sessions") ? api("/v1/sessions") : [],
  ]);
  if (state.device !== device || request !== state.refreshRead) return;
  state.workspaces = workspaces;
  state.sessions = sessions;
  const current = sessions.find(({id}) => id === state.active?.id);
  const preserveSessionRoot = current && current.workspace_id === state.workspace && current.root_id === state.root;
  if (state.root && !root() && !preserveSessionRoot) {
    const next = workspace() || workspaces[0];
    return selectRoot(next?.id || "", next?.roots[0]?.id || "");
  }
  if (!workspace()) state.workspace = workspaces[0]?.id || "";
  if (!root() && !preserveSessionRoot) state.root = workspace()?.roots[0]?.id || "";
  if (current) applyMetadata(current);
  renderNavigation();
  if (state.view === "management") await loadManagement();
  else if (state.view === "providers") await loadProviders();
  else if (state.view === "engine") await loadEngine();
  else if (["review", "files", "worktrees"].includes(state.view)) await loadProject(state.view, state.fileStack);
}

function renderNavigation() {
  options($("workspace"), state.workspaces.map((row) => [row.id, `${row.project} · ${row.name}`]), state.workspace, "No workspaces");
  const roots = workspace()?.roots || [];
  const rootOptions = roots.filter(({id}) => !historicalRoot() || id !== state.root).map((row) =>
    [row.id, row.environment && row.environment !== "windows" ? `${row.path} · ${row.environment}` : row.path]);
  if (state.root && !root()) {
    const label = executionBlock(state.active) === "root_relocated" ? "Original root" : "Removed root";
    rootOptions.unshift([state.root, `${label}${state.active?.cwd ? ` · ${state.active.cwd}` : ""}`]);
  }
  options($("root"), rootOptions, state.root, "No roots");
  const source = root();
  const context = $("context-roots");
  const selectedContext = new Set([...context.selectedOptions].map(({value}) => value));
  const compatible = roots.filter((row) => source && row.id !== source.id &&
    (row.environment || "windows") === (source.environment || "windows"));
  context.replaceChildren(...compatible.map(({id, path}) => new Option(path, id, false, selectedContext.has(id))));
  context.disabled = !compatible.length;
  $("new-session-target").textContent = source ? `${source.environment || "windows"} · ${source.path}` : "";
  $("new-session-sharing").hidden = !source || !state.sessions.some((session) =>
    usesDirectory(session, source.environment || "windows", source.path));
  $("new-workspace").hidden = !(has("create_workspaces") && supports("workspaces"));
  $("edit-workspace").hidden = !(workspace() && has("create_workspaces") && supports("workspaces"));
  $("session-search-field").hidden = !(has("view") && supports("sessions"));
  $("root-history").hidden = !(root() && has("view") && supports("sessions"));
  $("new-session").hidden = !(root() && has("create_sessions") && supports("sessions"));
  $("create-worktree").hidden = !(has("review_write") && source);
  $("create-worktree").textContent = source ? `Create worktree · ${source.environment || "windows"}` : "Create worktree";
  $("refresh").hidden = !has("view");
  renderProviderLogin();
  renderTrustedControls();
  renderSessionList();
  renderView();
  renderEnvironment();
  terminalView?.render();
}

function renderEnvironment() {
  const field = $("workspace-environment");
  $("workspace-environment-field").hidden = !state.environments.length;
  options(field, environmentOptions(field.value), field.value, "");
  for (const select of $("edit-roots").querySelectorAll("select")) {
    options(select, environmentOptions(select.value), select.value, "");
  }
}

function environmentOptions(current) {
  const rows = [["windows", "Windows"], ...state.environments.map((distro) =>
    [`wsl:${distro.name}`, `WSL · ${distro.name}`])];
  if (current && !rows.some(([id]) => id === current)) rows.push([current, current]);
  return rows;
}

function setStatus(id, message = "") {
  $(id).textContent = message;
  $(id).hidden = !message;
}

function resetWorkspaceEdit() {
  state.workspaceEdit = null;
  $("edit-workspace").open = false;
  $("workspace-edit-form").reset();
  $("edit-roots").replaceChildren();
  setStatus("workspace-edit-status");
}

function addEditRoot({id, path = "", environment = "windows"} = {}) {
  const row = elem("fieldset");
  row.append(elem("legend"));
  if (id) row.dataset.rootId = id;
  const pathLabel = elem("label", "Host path");
  const pathInput = elem("input");
  pathInput.required = true;
  pathInput.value = path;
  pathInput.autocomplete = "off";
  pathLabel.append(pathInput);
  const environmentLabel = elem("label", "Environment");
  const select = elem("select");
  options(select, environmentOptions(environment), environment, "");
  environmentLabel.append(select);
  const controls = elem("div");
  controls.className = "actions";
  const rootButton = (name, click) => {
    const control = elem("button", name);
    control.type = "button";
    control.addEventListener("click", click);
    return control;
  };
  const up = rootButton("Up", () => {
    if (row.previousElementSibling) row.after(row.previousElementSibling);
    updateEditRoots();
    (up.disabled ? down : up).focus();
  });
  const down = rootButton("Down", () => {
    if (row.nextElementSibling) row.before(row.nextElementSibling);
    updateEditRoots();
    (down.disabled ? up : down).focus();
  });
  const remove = rootButton("Remove", () => {
    const next = row.nextElementSibling || row.previousElementSibling;
    row.remove();
    updateEditRoots();
    (next?.querySelector("input") || $("add-root")).focus();
  });
  controls.append(up, down, remove);
  row.append(pathLabel, environmentLabel, controls);
  $("edit-roots").append(row);
  updateEditRoots();
  return pathInput;
}

function updateEditRoots() {
  const rows = [...$("edit-roots").children];
  rows.forEach((row, index) => {
    row.querySelector("legend").textContent = `Root ${index + 1}`;
    const [up, down, remove] = row.querySelectorAll("button");
    up.disabled = index === 0;
    down.disabled = index === rows.length - 1;
    up.setAttribute("aria-label", `Move root ${index + 1} up`);
    down.setAttribute("aria-label", `Move root ${index + 1} down`);
    remove.setAttribute("aria-label", `Remove root ${index + 1}`);
  });
  $("add-root").disabled = rows.length >= 32;
}

async function saveWorkspace() {
  const before = state.workspaceEdit;
  if (!before) return;
  const device = state.device;
  const form = $("workspace-edit-form");
  const roots = [...$("edit-roots").children].map((row) => ({
    ...(row.dataset.rootId ? {id: row.dataset.rootId} : {}),
    path: row.querySelector("input").value.trim(),
    environment: row.querySelector("select").value,
  }));
  const project = $("edit-project").value.trim();
  const name = $("edit-name").value.trim();
  if (!project || !name || roots.some(({path}) => !path)) {
    setStatus("workspace-edit-status", "Enter the project name, workspace name, and a path for each root.");
    return;
  }
  const patch = {expected: before.revision, project, name, roots};
  form.inert = true;
  setStatus("workspace-edit-status");
  try {
    const updated = await api(workspacePath(before.id), "PATCH", patch);
    if (state.device !== device) return;
    state.refreshRead++;
    state.workspaces = state.workspaces.map((row) => row.id === updated.id ? updated : row);
    if (state.workspace === updated.id) {
      const oldRoot = before.roots.find(({id}) => id === state.root);
      const nextRoot = root();
      const retainedHistory = oldRoot && state.active?.root_id === oldRoot.id;
      if (!retainedHistory && oldRoot && (!nextRoot || oldRoot.path !== nextRoot.path || oldRoot.environment !== nextRoot.environment)) {
        selectRoot(updated.id, nextRoot?.id || updated.roots[0]?.id || "", false);
      }
    }
    await refresh();
    if (state.workspaceEdit === before) resetWorkspaceEdit();
  } catch (error) {
    if (state.workspaceEdit !== before || error.status === 401) throw error;
    setStatus("workspace-edit-status", error.message);
    if (error.status === 409) await refresh();
  } finally {
    form.inert = false;
  }
}

function renderSessionList() {
  const query = $("session-search").value.trim().toLowerCase();
  const terms = query.split(/\s+/);
  const rows = state.sessions.filter((session) => {
    if (!query) return session.workspace_id === state.workspace && session.root_id === state.root;
    const owner = state.workspaces.find(({id}) => id === session.workspace_id);
    const text = [session.name, session.cwd, session.model, owner?.name, owner?.project,
      session.archived ? "archived" : "", session.pinned ? "pinned" : ""].join(" ").toLowerCase();
    return terms.every((term) => text.includes(term));
  });
  $("sessions").replaceChildren(...rows.map((session) => {
    const entry = button(session.name, () => openSession(session));
    entry.setAttribute("aria-pressed", String(state.active?.id === session.id));
    const status = [session.pinned && "Pinned", session.archived ? "Archived" : session.status,
      query && session.cwd].filter(Boolean);
    if (status.length) {
      const detail = elem("span", ` · ${status.join(" · ")}`);
      detail.className = "muted";
      entry.append(detail);
    }
    return entry;
  }));
  if (!rows.length && has("view")) {
    $("sessions").append(elem("p", query ? "No matching sessions." : "No sessions in this root."));
  }
}

function resetRootHistory() {
  state.historyRead++;
  $("root-history").open = false;
  $("root-history-form").reset();
  $("root-history-results").replaceChildren();
  setStatus("root-history-status");
}

async function loadRootHistory() {
  if (!root()) return;
  const request = ++state.historyRead;
  const device = state.device;
  const target = {workspace_id: state.workspace, root_id: state.root};
  const query = $("root-history-search").value.trim();
  const result = await api(`${rootPath()}/sessions?${new URLSearchParams({q: query})}`);
  if (request !== state.historyRead) return;
  const rows = result.sessions || [];
  $("root-history-results").replaceChildren(...rows.map((row) => {
    const name = row.name || "Untitled session";
    const imported = Boolean(row.imported_id);
    const entry = button(`${imported ? "Open" : "Import"} ${name}`, async () => {
      let session;
      if (row.imported_id) {
        session = state.sessions.find(({id}) => id === row.imported_id);
        if (!session) {
          await refresh();
          session = state.sessions.find(({id}) => id === row.imported_id);
        }
        if (!session) throw new Error("The imported session is no longer available.");
      } else {
        session = await api("/v1/sessions", "POST", {...target, name, resume: row.path});
        if (state.device !== device) return;
        state.sessions = [session, ...state.sessions.filter(({id}) => id !== session.id)];
        if (request === state.historyRead) {
          row.imported_id = session.id;
          entry.textContent = `Open ${name}`;
        }
      }
      if (request === state.historyRead && state.device === device) openSession(session);
    });
    if (!imported && !has("create_sessions")) entry.disabled = true;
    const date = new Date(typeof row.updated === "number" ? row.updated * 1000 : row.updated);
    if (row.updated && !Number.isNaN(date.valueOf())) {
      const updated = elem("span", ` · ${date.toLocaleString()}`);
      updated.className = "muted";
      entry.append(updated);
    }
    return entry;
  }));
  setStatus("root-history-status", result.truncated ? "The host returned a partial history list." :
    rows.length ? "" : "No OMP history found for this root.");
}

function openSession(session) {
  state.view = "session";
  if (state.workspace !== session.workspace_id || state.root !== session.root_id) {
    selectRoot(session.workspace_id, session.root_id);
  }
  selectSession(session);
}

function renderView() {
  const available = {
    session: true,
    review: Boolean(root() && has("review") && supports("review")),
    worktrees: Boolean(workspace() && has("review")),
    files: Boolean(root() && has("files") && supports("files")),
    engine: has("admin"),
    providers: Boolean(has("admin") && root() && supports("providers")),
    management: Boolean(has("admin") && root() && supports("management")),
    terminal: has("terminal"),
  };
  if (!available[state.view]) state.view = "session";
  for (const tab of tabs) {
    const name = tab.dataset.view;
    tab.hidden = !available[name];
    tab.setAttribute("aria-pressed", String(name === state.view));
    $(`view-${name}`).hidden = name !== state.view;
  }
}

function selectRoot(workspaceId, rootId, load = true) {
  resetSubagentPanel();
  if (workspaceId !== state.workspace) {
    $("worktree-list").replaceChildren();
    resetWorkspaceEdit();
  }
  resetRootHistory();
  resetSessionHistory();
  resetManagement();
  resetRelease();
  resetEngine();
  $("engine-path-form").reset();
  resetProviders();
  resetFileSearch();
  state.workspace = workspaceId;
  state.root = rootId;
  state.fileStack = [];
  resetReview();
  resetFileEditor();
  resetFilePath();
  renderQueue();
  state.projectRead++;
  state.active = null;
  renderDraft();
  renderNavigation();
  renderSession();
  saveNavigation();
  if (load && state.view === "management") return loadManagement();
  if (load && state.view === "providers") return loadProviders();
  if (load && state.view === "engine") return loadEngine();
  if (load && ["review", "files", "worktrees"].includes(state.view)) return loadProject(state.view);
}

function selectSession(session, attachOnOpen = true) {
  $("provider-key").value = "";
  state.view = "session";
  renderView();
  if (state.active?.id === session.id) return;
  resetSubagentPanel();
  const active = {
    ...session, cursor: 0, epoch: null, messages: [], live: new Map(), dialogs: new Map(), runningTools: new Map(), commandOutput: [],
    events: [], pendingActions: new Map(), attached: undefined, gap: false, actionStatus: "",
    models: [], commands: [], initialState: true, attachOnOpen, recovering: false,
    historyRequest: null, pageCursors: [null], historyIndex: 0,
  };
  if (!state.drafts.has(session.id)) {
    state.drafts.set(session.id, {text: "", files: [], mode: "prompt", status: "", sending: false,
      saved: null, dirty: false, draftStatus: "", conflict: false, syncing: false, unavailable: false});
  }
  active.draft = state.drafts.get(session.id);
  state.active = active;
  resetSessionHistory();
  renderQueue();
  renderDraft();
  renderSessionStats();
  renderThinkingLevels();
  $("rename").value = session.name;
  $("metadata-name").value = session.name;
  $("session-metadata").open = false;
  $("commands").replaceChildren();
  $("model-form").hidden = true;
  renderMessages($("messages"), []);
  $("extensions").replaceChildren();
  renderNavigation();
  renderSession();
  saveNavigation();
  poll(active);
  if (has("session_actions") && !active.archived) run(() => syncDraft(active, "read"));
}

async function poll(active) {
  if (state.active !== active) return;
  try {
    const query = new URLSearchParams({after: active.cursor});
    if (active.epoch) query.set("epoch", active.epoch);
    const page = await api(`${sessionPath(active.id)}/events?${query}`);
    if (state.active !== active) return;
    const epochChanged = active.epoch && page.epoch && active.epoch !== page.epoch;
    const wasAttached = active.attached;
    if (epochChanged || page.cursor < active.cursor) {
      active.cursor = 0;
      active.events = [];
      active.messages = [];
      active.live.clear();
      active.dialogs.clear();
      active.pendingActions.clear();
      active.historyRequest = active.queueRequest = null;
      active.contextUsage = null;
      active.mcpResult = "";
      active.mcpReauthCommand = "";
      active.commandOutput.length = 0;
      resetSubagentPanel(false);
      resetSessionHistory();
      active.recovering = null;
      active.historyAfterSettle = false;
      active.historyBranchChanged = false;
      $("extensions").replaceChildren();
    }
    if (active.draft.submission?.epoch && page.epoch !== active.draft.submission.epoch) {
      active.draft.sending = false;
      active.draft.submission = null;
      active.draft.status = "The host restarted. Check the transcript before sending again.";
      renderDraft();
    }
    const fork = state.forks.get(active.id);
    if (fork?.epoch && page.epoch !== fork.epoch) state.forks.delete(active.id);
    active.epoch = page.epoch || null;
    active.status = page.status;
    active.interruption_reason = page.interruption_reason;
    active.attached = page.attached;
    const previousBlock = executionBlock(active);
    if (typeof page.root_registered === "boolean") active.root_registered = page.root_registered;
    if (Object.hasOwn(page, "execution_block")) active.execution_block = page.execution_block;
    active.hasSavedHistory = page.has_saved_history;
    if (previousBlock !== executionBlock(active)) renderNavigation();
    if (wasAttached !== undefined && wasAttached !== active.attached) {
      if (active.historyRequest) active.pendingActions.delete(active.historyRequest);
      active.historyRequest = null;
      active.pageCursors = [null];
      active.historyIndex = 0;
      resetSessionHistory();
    }
    if (!page.attached && wasAttached) {
      active.contextUsage = null;
      active.historyBranchChanged = false;
      resetSubagentPanel();
    }
    if (!page.attached && active.queue) {
      active.queue = null;
      renderQueue();
    }
    active.gap = active.gap || page.gap;
    if (page.gap) {
      active.live.clear();
      active.recovering = null;
    }
    if (epochChanged || page.gap || !page.attached) active.runningTools.clear();
    let changed = Boolean(epochChanged || page.gap);
    for (const row of page.events) {
      if (row.seq > active.cursor) {
        applyEvent(active, row.event);
        if (state.active !== active) return;
        const frame = row.event;
        const messages = ["get_messages", "get_messages_page"].includes(frame.command) && frame.data?.messages;
        if (Array.isArray(messages)) {
          const {messages: _, ...data} = frame.data;
          active.events.push({...row, event: {...frame, data: {...data, messageCount: messages.length}}});
        } else active.events.push(row);
        changed = true;
      }
    }
    active.cursor = page.cursor;
    active.events.splice(0, Math.max(0, active.events.length - 60));
    for (const [id, request] of active.pendingActions) {
      if (!request.viewDeadline || (page.attached && performance.now() < request.viewDeadline)) continue;
      active.pendingActions.delete(id);
      const message = page.attached ? "OMP did not return the transcript page. Try Load transcript again." : "OMP detached before returning the transcript page.";
      if (request.restore && active.recovering === request.restore) {
        active.recovering = null;
        active.actionStatus = message;
      }
      if (active.historyRequest === id) {
        active.historyRequest = null;
        setStatus("history-status", message);
      }
    }
    if (Array.isArray(page.pending)) {
      const pending = new Set(page.pending.map(({id}) => id));
      for (const id of active.dialogs.keys()) if (!pending.has(id)) active.dialogs.delete(id);
      for (const item of page.pending) noteDialog(active, item);
    }
    renderSession(changed);
    if (page.attached && $("subagent-panel").open && has("session_actions") && !active.archived &&
        (epochChanged || page.gap || wasAttached === false)) {
      if (page.gap && active.subagents) clearSubagentRequests(active.subagents);
      await refreshSubagents(active);
    }
    const savedDetached = !page.attached && (hasSavedHistory(active) || Boolean(active.omp_file));
    if (!active.archived && !active.metadataBusy && has("session_actions") &&
        active.initialState && active.attachOnOpen) {
      active.initialState = false;
      if (!savedDetached && hasExecutionRoot(active)) await sendAction("get_state", {}, active);
    }
    const firstView = active.initialState && (has("session_actions") || canViewHistory(active));
    if ((has("session_actions") || canViewHistory(active)) && !active.archived && !active.metadataBusy &&
        page.attached && !active.recovering &&
        (firstView || page.gap || active.historyBranchChanged || active.historyAfterSettle && active.status === "idle")) {
      active.initialState = false;
      active.historyAfterSettle = false;
      active.historyBranchChanged = false;
      restoreConversation(active);
    }
    if (state.active === active) $("connection").textContent = `${state.device.name} · ${location.host}`;
  } catch (error) {
    if (state.active !== active) return;
    if (error.status === 401) showPair("This device’s access expired or was revoked.");
    else {
      const status = error.status ? error.message : "Connection interrupted";
      $("connection").textContent = `${location.host} · ${status}`;
      if (error.status && error.status !== 403) {
        active.actionStatus = error.message;
        renderSession(false);
      }
    }
  }
  if (state.active === active) window.setTimeout(() => poll(active), document.hidden ? 5000 : active.recovering ? 100 : 1000);
}

function contentBlocks(content) {
  if (typeof content === "string") return new Map([[0, content]]);
  return new Map((Array.isArray(content) ? content : []).flatMap((block, index) => {
    if (block.type === "text") return [[index, block.text]];
    if (block.type === "image") return [[index, "[Image]"]];
    return [];
  }));
}

function wireMessage(message) {
  const {role, content} = message;
  if (role === "fileMention") {
    const text = (Array.isArray(message.files) ? message.files : []).flatMap(file => {
      if (typeof file?.path !== "string") return [];
      const suffix = file.skippedReason === "tooLarge" ? " (contents omitted: too large)" :
        file.skippedReason === "binary" ? " (contents omitted: binary file)" :
        file.skippedReason ? " (contents omitted)" : "";
      return [file.path + suffix];
    }).join("\n");
    return {role, blocks: contentBlocks(text)};
  }
  return {
    role, blocks: contentBlocks(content),
    tools: Array.isArray(content) ? content.filter(({type}) => type === "toolCall") : [],
    result: role === "toolResult" ? [message.toolName, message.isError] : null,
  };
}

function messageEvent(active, event) {
  const update = event.assistantMessageEvent || {};
  const message = event.message || update.partial || {};
  const role = message.role || "assistant";
  const key = event.messageId || role;
  if (!active.live.has(key)) {
    const row = {role, blocks: new Map()};
    active.live.set(key, row);
    active.messages.push(row);
  }
  const row = active.live.get(key);
  row.streaming = event.type !== "message_end";
  if (typeof message.content === "string" || message.content?.length || role === "toolResult" || role === "fileMention") {
    Object.assign(row, wireMessage({...message, role}));
  } else {
    const index = update.contentIndex ?? 0;
    if (update.type === "text_delta") row.blocks.set(index, (row.blocks.get(index) || "") + update.delta);
    if (update.type === "text_end") row.blocks.set(index, update.content);
  }
  if (event.type === "message_end") active.live.delete(key);
}

function noteDialog(active, event) {
  if (event.id && ["select", "confirm", "input", "editor", "ask", "form"].includes(event.method)
      && !active.dialogs.has(event.id)) {
    active.dialogs.set(event.id, event);
  }
}

function applyEvent(active, event) {
  if (["message_start", "message_update", "message_end"].includes(event.type)) {
    messageEvent(active, event);
  } else if (event.type === "extension_ui_request") {
    if (event.method === "cancel") active.dialogs.delete(event.targetId);
    else if (event.method === "notify") active.actionStatus = event.message;
    else if (event.method === "set_editor_text" && !$("message").value && !active.initialState) {
      setDraftText(active, event.text || "", false);
    } else noteDialog(active, event);
  } else if (event.type === "host_dialog_resolved") {
    active.dialogs.delete(event.id);
    active.actionStatus = "Extension response delivered.";
  } else if (["subagent_lifecycle", "subagent_progress"].includes(event.type) && active.subagents && has("session_actions")) {
    applySubagentEvent(active.subagents, event);
  } else if (event.type === "queue_update") {
    active.queue = event;
    renderQueue(active);
  } else if (event.type === "tool_execution_start" && event.toolCallId && event.toolName) {
    active.runningTools.set(event.toolCallId, event.toolName);
  } else if (event.type === "tool_execution_end") {
    active.runningTools.delete(event.toolCallId);
  } else if (event.type === "command_output" && typeof event.text === "string" && event.text) {
    const limit = 16 * 1024;
    const text = event.text.length > limit ? `${event.text.slice(0, limit).toWellFormed()}\n… Output shortened. See the event log for the full frame.` : event.text;
    active.commandOutput.unshift(text);
    active.commandOutput.length = Math.min(active.commandOutput.length, 8);
    $("command-output").open = true;
  } else if (["session_settled", "host_engine_exit", "host_detached"].includes(event.type)) {
    active.runningTools.clear();
  } else if (event.type === "prompt_result") {
    active.actionStatus = event.status === "error" ? event.error?.message || "Prompt failed." :
      event.status === "aborted" ? "Prompt stopped." : "Prompt completed.";
  } else if (event.type === "extension_error") {
    active.actionStatus = event.error || "Extension failed";
  } else if (event.type === "host_session_forked" && event.session && isCurrentFork(active, event)) {
    state.forks.delete(active.id);
    const row = event.session;
    state.sessions = [row, ...state.sessions.filter(({id}) => id !== row.id)];
    openSession(row);
  } else if (event.type === "host_protocol_error" && active.historyRequest) {
    const request = active.pendingActions.get(active.historyRequest);
    active.pendingActions.delete(active.historyRequest);
    active.historyRequest = null;
    if (request?.action === "get_tree") {
      run(() => requestHistory("get_entries", {}, 0, true));
    } else if (!state.forks.has(active.id)) {
      setStatus("history-status", event.message || "OMP returned an unreadable history response.");
    }
  } else if (event.type === "host_protocol_error" && active.recovering) {
    active.recovering = null;
    active.actionStatus = event.message || "OMP returned an unreadable history response.";
  } else if (event.type === "host_fork_error" && isCurrentFork(active, event)) {
    state.forks.delete(active.id);
    active.historyRequest = null;
    setStatus("history-status", event.message || "The host could not register the fork.");
  } else if (event.type === "model_changed") {
    active.model = event.model || active.model;
  } else if (event.type === "response") {
    handleResponse(active, event);
  }
}

function isCurrentFork(active, event) {
  return state.forks.get(active.id)?.id === event.id && Boolean(event.id);
}

function handleResponse(active, event) {
  const request = active.pendingActions.get(event.id);
  active.pendingActions.delete(event.id);
  if (event.command === "get_messages_page" && request?.restore) {
    if (active.recovering === request.restore) {
      if (event.success) restoreConversation(active, event.data);
      else if (event.code === "stale_cursor" && !request.restore.restarted) {
        active.recovering = {rows: [], restarted: true};
        restoreConversation(active);
      } else {
        active.recovering = null;
        active.historyAfterSettle = event.code === "session_busy";
        active.actionStatus = event.error || "OMP could not restore the conversation.";
      }
    }
    return;
  }
  if (event.command === "get_messages_page" && event.id === "host:history") {
    if (active.attachOnOpen && active.attached && event.success &&
        (has("session_actions") || canViewHistory(active)) && !active.recovering) {
      if (!has("session_actions")) active.initialState = false;
      restoreConversation(active, event.data);
    }
    return;
  }
  if (request?.subagent) {
    handleSubagentResponse(active, request.subagent, event);
    return;
  }
  if (active.queueRequest && active.queueRequest === event.id) {
    active.queueRequest = null;
    renderQueue(active);
  }
  if (active.draft.submission && active.draft.submission.id === event.id) {
    finishPrompt(active, active.draft.submission, event);
  }
  if (request?.history) {
    handleHistoryResponse(active, request, event);
  } else if (event.command === "fork" && isCurrentFork(active, event) &&
      (event.success === false || event.data === false || event.data?.cancelled)) {
    state.forks.delete(active.id);
    setStatus("history-status", event.error || "Fork cancelled.");
  }
  if (event.command === "navigate_tree" && event.success === true && !event.data?.cancelled && !event.data?.aborted) {
    if (active.historyRequest) active.pendingActions.delete(active.historyRequest);
    active.historyRequest = null;
    active.historyIndex = 0;
    active.pageCursors = [null];
    active.recovering = null;
    active.live.clear();
    active.historyBranchChanged = active.attached;
    resetSessionHistory();
  }
  if (event.success === false) {
    if (queueActions.includes(event.command)) setStatus("queue-status", event.error || "OMP rejected the queue action.");
    active.actionStatus = `${event.command}: ${event.error}`;
    return;
  }
  const data = event.data;
  if (event.command === "mcp_check") {
    active.actionStatus = "";
    active.mcpResult = [data?.message, ...(data?.tools || []).map((tool) => `  • ${tool}`)].filter(Boolean).join("\n");
    active.mcpReauthCommand = typeof data?.reauth_command === "string" ? data.reauth_command : "";
  } else if (event.command === "get_messages") {
    const messages = data?.messages || data;
    if (Array.isArray(messages)) replaceConversation(active, messages);
  } else if (event.command === "get_available_models") {
    active.models = (data?.models || data || []).filter((model) => model.id && model.provider);
    options($("models"), active.models.map((model, index) =>
      [String(index), `${model.name || model.id} · ${model.provider}`]), "");
    $("model-form").hidden = !active.models.length;
  } else if (["get_commands", "get_available_commands"].includes(event.command)) {
    active.commands = data?.commands || data || [];
    $("commands").replaceChildren(...active.commands.map((command) =>
      button(`/${command.name}${command.description ? ` · ${command.description}` : ""}`, () => {
        setDraftText(active, `/${command.name} `);
        $("message").focus();
      })));
  } else if (event.command === "get_state") {
    if (data?.queuedMessages) {
      active.queue = data.queuedMessages;
      renderQueue(active);
    }
    active.model = data?.model;
    active.contextUsage = data?.contextUsage;
    if (Array.isArray(data?.thinkingLevels)) active.thinkingLevels = data.thinkingLevels;
    if (data?.thinkingLevel) active.thinkingLevel = data.thinkingLevel;
    renderThinkingLevels(active);
  } else if (event.command === "get_available_thinking_levels") {
    if (Array.isArray(data?.levels)) {
      const ompSelectors = (active.thinkingLevels || []).filter((level) => level === "auto" || level === "inherit");
      active.thinkingLevels = [...ompSelectors, ...data.levels];
      renderThinkingLevels(active);
    }
  } else if (event.command === "get_session_stats") {
    renderSessionStats(data);
  } else if (event.command === "set_model") {
    active.model = data?.model || data || request?.data.modelId;
    delete active.thinkingLevels;
    renderThinkingLevels(active);
    sendAction("get_state", {}, active).catch((error) => {
      if (active === state.active) notice(error.message);
    });
  } else if (event.command === "set_thinking_level") {
    if (request) {
      active.thinkingLevel = request.data.level;
      renderThinkingLevels(active);
    }
  } else if (event.command === "set_session_name" && request) {
    if ($("metadata-name").value === active.name) $("metadata-name").value = request.data.name;
    active.name = request.data.name;
    const row = state.sessions.find(({id}) => id === active.id);
    if (row) row.name = active.name;
    renderSessionList();
  }
  if (request?.queue && queueActions.includes(event.command)) {
    const status = event.command === "remove_queued_message" ? (data?.removed ? "Removed from queue." : "That message has left the queue.") :
      event.command === "promote_queued_message" ? (data?.promoted ? "Moved to steering." : "That follow-up has left the queue.") :
      (data?.aborted ? "Stopped the current work and delivered the queue." : "No work was stopped.");
    setStatus("queue-status", status);
  }
  if (request && !request.history && event.command !== "prompt") active.actionStatus = `${event.command.replaceAll("_", " ")} completed.`;
  else if (request && data?.agentInvoked === false) active.actionStatus = "OMP command completed.";
}

function replaceConversation(active, messages) {
  const incoming = messages.map(wireMessage);
  for (const [key, row] of active.live) {
    const match = incoming.findLast((message) => message.role === row.role &&
      blockText(message).startsWith(blockText(row)));
    if (match) {
      match.streaming = true;
      active.live.set(key, match);
    }
    else incoming.push(row);
  }
  active.messages = incoming;
  active.gap = false;
}

function restoreConversation(active, page) {
  const restore = active.recovering ||= {rows: [], restarted: false};
  if (page) {
    const seen = (restore.seen || 0) + (page.messages?.length || 0);
    if (!Array.isArray(page.messages) || !Number.isSafeInteger(page.totalMessages) ||
        (restore.total !== undefined && restore.total !== page.totalMessages) ||
        (page.nextCursor ? !page.messages.length || seen >= page.totalMessages : seen !== page.totalMessages)) {
      active.recovering = null;
      active.actionStatus = "OMP returned an inconsistent transcript snapshot.";
      return;
    }
    restore.seen = seen;
    restore.total = page.totalMessages;
    restore.rows = restore.rows.concat(page.messages).slice(-150);
    if (!page.nextCursor) {
      replaceConversation(active, restore.rows);
      active.recovering = null;
      active.actionStatus = "";
      return;
    }
  }
  restore.cursor = page?.nextCursor;
  const data = {limit: 128, ...(restore.cursor ? {cursor: restore.cursor} : {})};
  sendAction("get_messages_page", data, active, {restore}).catch(error => {
    if (state.active !== active || active.recovering !== restore) return;
    active.recovering = null;
    if (error.status === 401) showPair("This device’s access expired or was revoked.");
    else {
      active.actionStatus = error.message;
      renderSession(false);
    }
  });
}

function renderThinkingLevels(active) {
  const levels = active?.thinkingLevels || ["off", "minimal", "low", "medium", "high", "xhigh", "auto"];
  const selected = active?.thinkingLevel || "off";
  const choices = [...new Set([...levels, selected])];
  options($("thinking-level"), choices.map((level) => [level, level]), selected, "");
}

function renderSessionStats(data) {
  const list = $("session-stats");
  const stats = [
    ["Messages", data?.totalMessages], ["User messages", data?.userMessages],
    ["Assistant messages", data?.assistantMessages], ["Tool calls", data?.toolCalls],
    ["Input tokens", data?.tokens?.input], ["Output tokens", data?.tokens?.output],
    ["Reasoning tokens", data?.tokens?.reasoning], ["Total tokens", data?.tokens?.total],
    ["Premium requests", data?.premiumRequests], ["Cost (USD)", data?.cost],
  ].filter(([, value]) => Number.isFinite(value));
  list.replaceChildren(...stats.flatMap(([label, value]) => [elem("dt", label),
    elem("dd", value.toLocaleString(undefined, {maximumFractionDigits: 6}))]));
  list.hidden = !stats.length;
}

const blockText = (row) => [...row.blocks].sort(([a], [b]) => a - b).map(([, value]) => value).filter(Boolean).join("\n\n");

function showCommandOutput(chunks = []) {
  const panel = $("command-output");
  panel.hidden = !chunks.length;
  const text = chunks.join("\n\n");
  if ($("command-output-text").textContent !== text) $("command-output-text").textContent = text;
}

function renderSession(changed = true) {
  const active = state.active;
  $("session-title").textContent = active?.name || "Choose a session";
  const interruption = {
    host_shutdown: "Interrupted by host shutdown",
    host_exit: "Interrupted by unexpected host exit",
    host_restart_unknown: "Interrupted after host restart",
    os_restart: "Interrupted by Windows restart",
    engine_exit: "Interrupted by OMP exit",
  };
  $("session-status").textContent = active?.archived ? "Archived" :
    active?.status === "interrupted" ? interruption[active.interruption_reason] || "Interrupted" : active?.status || "";
  const model = active?.model?.name || active?.model?.id || (typeof active?.model === "string" ? active.model : "");
  $("session-meta").textContent = [model, active?.environment, active?.cwd].filter(Boolean).join(" · ");
  $("session-sharing").hidden = !active?.cwd || !state.sessions.some((session) => session.id !== active.id &&
    usesDirectory(session, active.environment || "windows", active.cwd));
  const {tokens, contextWindow} = active?.contextUsage || {};
  setStatus("session-context", Number.isFinite(tokens) && Number.isFinite(contextWindow) ?
    `Context: ${tokens.toLocaleString()} / ${contextWindow.toLocaleString()} tokens` : "");
  const writable = Boolean(active && has("session_actions"));
  $("session-controls").hidden = !writable || active.archived || !hasExecutionRoot(active);
  const block = executionBlock(active);
  const targetStatus = {
    root_removed: "This session’s execution root was removed.",
    root_relocated: "This session belongs to the root’s original checkout.",
    context_changed: "This session’s context roots changed. Restore them or start a new session.",
  }[block];
  setStatus("session-root-status", targetStatus ?
    targetStatus + (hasSavedHistory(active) ? " Open its saved transcript from Session history." : "") : "");
  $("open-registered-root").hidden = block !== "root_relocated";
  $("restore-conversation").hidden = !active?.attached;
  $("restore-conversation").disabled = Boolean(active?.recovering);
  $("mcp-check-form").hidden = !writable || active.archived || !supports("mcp-check");
  $("mcp-check-submit").disabled = !active?.attached || ["starting", "working", "waiting"].includes(active.status) ||
    [...active.pendingActions.values()].some(({action}) => action === "mcp_check");
  if ($("mcp-check-result").textContent !== (active?.mcpResult || "")) {
    setStatus("mcp-check-result", active?.mcpResult || "");
  }
  $("mcp-reauth-copy").hidden = $("mcp-check-form").hidden || !active?.mcpReauthCommand;
  const detached = writable && hasExecutionRoot(active) && !active.archived && active.attached === false && hasSavedHistory(active);
  $("detached-actions").hidden = !detached;
  const canHandoff = detached && has("terminal") && supports("terminal-resume");
  $("open-saved-terminal").hidden = $("saved-terminal-help").hidden = !canHandoff;
  if (!writable) renderSessionStats();
  if ((!writable || active.archived) && active?.subagents) resetSubagentPanel();
  $("session-metadata").hidden = !writable;
  $("session-history").hidden = !(writable || canViewHistory(active) || canViewSavedHistory(active)) || !supports("sessions");
  renderHistoryControls(active);
  $("pin-session").textContent = active?.pinned ? "Unpin" : "Pin";
  $("archive-session").textContent = active?.archived ? "Restore" : "Archive";
  $("archive-session").hidden = !active?.archived && !supports("detach");
  for (const id of ["save-session-name", "pin-session", "archive-session"]) {
    $(id).disabled = Boolean(active?.metadataBusy);
  }
  setStatus("event-gap", active?.recovering ? "Loading saved conversation…" :
    !writable && active?.actionStatus ? active.actionStatus :
    active?.gap ? "Some live events expired. Refresh the transcript to recover saved messages." : "");
  const tools = active?.attached ? [...active.runningTools.values()] : [];
  const running = tools.length ? `Running tools · ${tools.slice(0, 8).join(", ")}${tools.length > 8 ? ` and ${tools.length - 8} more` : ""}` : "";
  if ($("running-tools").textContent !== running) setStatus("running-tools", running);
  showCommandOutput(active?.commandOutput);
  $("event-details").hidden = !active;
  $("abort").disabled = active?.attached === false;
  $("detach").hidden = !(active?.attached && supports("detach"));
  const actionStatus = active?.actionStatus || "";
  $("action-status").hidden = !actionStatus;
  $("action-status").textContent = actionStatus;
  if (changed) {
    const list = $("messages");
    const stick = list.scrollHeight - list.scrollTop - list.clientHeight < 36;
    renderMessages(list, (active?.messages || []).slice(-150));
    if (stick) list.scrollTop = list.scrollHeight;
    renderEventLog();
  }
  renderDialogs(active);
}

function clearSubagentRequests(panel) {
  for (const request of panel.requests.values()) clearTimeout(request.timer);
  panel.requests.clear();
}

function resetSubagentPanel(close = true) {
  if (state.active?.subagents) {
    clearSubagentRequests(state.active.subagents);
    state.active.subagents = null;
  }
  if (close) $("subagent-panel").open = false;
  $("subagent-message").value = "";
  renderSubagents();
}

function renderSubagents(panel) {
  const select = $("subagent-picker");
  const rows = [...(panel?.rows.values() || [])].sort((a, b) => a.index - b.index || a.id.localeCompare(b.id));
  const choices = rows.map((row) => [row.id,
    `${row.id} · ${row.agent} · ${row.status || "No longer listed"}`]);
  if (!choices.length) choices.push(["", "No subagents"]);
  if (choices.length !== select.length || choices.some(([id, label], i) =>
    select.options[i].value !== id || select.options[i].text !== label)) {
    options(select, choices, select.value);
  }
  const row = panel?.rows.get(select.value);
  const transcript = panel?.transcript;
  const progress = row?.progress;
  setStatus("subagent-progress", [row?.description, row?.task, row?.assignment,
    row?.status === "running" && progress?.currentTool && `Current tool: ${progress.currentTool}`,
    Number.isFinite(progress?.toolCount) && `${progress.toolCount} tool calls`,
    Number.isFinite(progress?.requests) && `${progress.requests} requests`,
  ].filter(Boolean).join(" · "));
  setStatus("subagent-status", [...new Set([panel?.status, panel?.subscriptionError].filter(Boolean))].join(" "));
  const live = row?.status === "running" && state.active?.attached !== false;
  const changing = panel?.requests.has("steer_subagent") || panel?.requests.has("cancel_subagent");
  $("subagent-message").disabled = $("subagent-steer").querySelector("button").disabled = !live || changing;
  $("subagent-cancel").disabled = !live || changing;
  $("subagent-load").disabled = !row || state.active?.attached === false || Boolean(panel?.requests.has("get_subagent_messages"));
  $("subagent-refresh").disabled = Boolean(panel?.requests.has("get_subagents"));
  renderMessages($("subagent-transcript"), transcript?.id === row?.id ? transcript?.rows || [] : []);
}

function applySubagentEvent(panel, {type, payload}) {
  const progress = type === "subagent_progress" ? payload?.progress : undefined;
  const id = progress?.id || payload?.id;
  if (!id) return;
  const previous = panel.rows.get(id);
  const {agent, index, description, task, assignment, sessionFile} = payload;
  if (sessionFile && previous?.sessionFile && sessionFile !== previous.sessionFile && panel.transcript?.id === id) {
    panel.transcript = null;
  }
  panel.rows.set(id, {...previous, id, agent, index,
    description: description ?? progress?.description ?? previous?.description,
    task: task ?? previous?.task, assignment: assignment ?? previous?.assignment,
    sessionFile: sessionFile ?? previous?.sessionFile,
    status: progress?.status ?? (payload.status === "started" ? "running" : payload.status),
    progress: progress ?? (payload.status === "started" ? undefined : previous?.progress),
  });
  if ($("subagent-panel").open) renderSubagents(panel);
}

async function refreshSubagents(active = state.active) {
  if (!active || state.active !== active || active.archived || !has("session_actions")) return;
  active.subagents ||= {rows: new Map(), requests: new Map(), transcript: null, subscribed: false, status: ""};
  const panel = active.subagents;
  if (!panel.subscribed) await requestSubagent("set_subagent_subscription", {level: "progress"}, active);
  if (active.subagents === panel) await requestSubagent("get_subagents", {}, active);
}

async function requestSubagent(action, data, active = state.active, transcript = null) {
  const panel = active?.subagents;
  if (!panel || active.archived || active !== state.active || !has("session_actions") || panel.requests.has(action)) return;
  const request = {action, panel, data, transcript};
  if (action !== "set_subagent_subscription") panel.status = "Waiting for OMP…";
  request.timer = window.setTimeout(() => {
    if (active !== state.active || active.subagents !== panel || panel.requests.get(action) !== request) return;
    panel.requests.delete(action);
    panel.status = "OMP did not confirm this request. Check the subagent state before retrying.";
    renderSubagents(panel);
  }, 20000);
  panel.requests.set(action, request);
  renderSubagents(panel);
  try {
    await sendAction(action, data, active, {subagent: request});
  } catch (error) {
    if (panel.requests.get(action) !== request) return;
    clearTimeout(request.timer);
    panel.requests.delete(action);
    if (error.status === 401) throw error;
    panel.status = error.message;
    if (state.active === active && active.subagents === panel) renderSubagents(panel);
  }
}

function handleSubagentResponse(active, request, event) {
  const {action, panel, transcript} = request;
  if (active.subagents !== panel || panel.requests.get(action) !== request) return;
  clearTimeout(request.timer);
  panel.requests.delete(action);
  const data = event.data;
  if (event.success === false) {
    const message = event.error || "OMP rejected the subagent request.";
    if (action === "set_subagent_subscription") panel.subscriptionError = message;
    else panel.status = message;
  } else if (action === "set_subagent_subscription") {
    panel.subscribed = data?.level === "progress" || data?.level === "events";
    panel.subscriptionError = panel.subscribed ? "" : "OMP did not confirm progress forwarding.";
  } else if (action === "get_subagents") {
    for (const [id, row] of panel.rows) {
      if (row.status === "pending" || row.status === "running") panel.rows.set(id, {...row, status: null});
    }
    for (const row of data?.subagents || []) panel.rows.set(row.id, row);
    if (panel.status === "Waiting for OMP…") panel.status = panel.rows.size ? "" : "No subagents reported by OMP.";
  } else if (action === "get_subagent_messages") {
    if (panel.transcript === transcript) {
      const rows = (data?.messages || []).map(wireMessage);
      transcript.rows = (data?.reset ? rows : transcript.rows.concat(rows)).slice(-150);
      transcript.nextByte = data?.nextByte ?? transcript.nextByte;
      panel.status = transcript.rows.length ? "" : "No subagent messages available.";
    } else if (panel.status === "Waiting for OMP…") {
      panel.status = "";
    }
  } else if (action === "steer_subagent") {
    if ($("subagent-picker").value === request.data.subagentId && $("subagent-message").value === request.data.message) {
      $("subagent-message").value = "";
    }
    panel.status = "Steering message accepted by OMP.";
  } else if (action === "cancel_subagent") {
    panel.status = data?.cancelled ? "OMP confirmed cancellation." : "OMP did not cancel this subagent.";
  }
  renderSubagents(panel);
}

function loadSubagentMessages() {
  const active = state.active;
  const panel = active?.subagents;
  const id = $("subagent-picker").value;
  if (!panel?.rows.has(id) || active.attached === false) return;
  if (panel.transcript?.id !== id) panel.transcript = {id, nextByte: 0, rows: []};
  return requestSubagent("get_subagent_messages", {subagentId: id, fromByte: panel.transcript.nextByte}, active, panel.transcript);
}

function changeSubagent(action) {
  const active = state.active;
  const panel = active?.subagents;
  const subagentId = $("subagent-picker").value;
  if (panel?.rows.get(subagentId)?.status !== "running" || active.attached === false ||
      panel.requests.has("steer_subagent") || panel.requests.has("cancel_subagent")) return;
  if (action === "cancel_subagent") {
    if (window.confirm(`Cancel subagent “${subagentId}”?`)) return requestSubagent(action, {subagentId});
  } else {
    const message = $("subagent-message").value;
    if (message.trim()) return requestSubagent(action, {subagentId, message});
  }
}

const queueActions = ["remove_queued_message", "promote_queued_message", "abort_and_deliver_queue"];

function renderQueue(active) {
  const {steering = [], followUp = [], liveSteered = 0} = active?.queue || {};
  const count = steering.length + followUp.length;
  $("prompt-queue").hidden = !(count || liveSteered || $("queue-status").textContent);
  $("deliver-queue").disabled = !count || Boolean(active?.queueRequest);
  $("queue-summary").textContent = `Queued messages (${count + liveSteered})`;
  if (!active) {
    $("prompt-queue").hidden = true;
    $("prompt-queue").open = false;
    setStatus("queue-status");
  }
  const entries = [];
  for (const [queue, messages] of [["steering", steering], ["followUp", followUp]]) {
    for (const message of messages) {
      const row = elem("div");
      row.className = "queued-message";
      const controls = elem("div");
      controls.className = "actions";
      const remove = button("Remove", () => queueAction("remove_queued_message", {queue, message}, active));
      controls.append(remove);
      if (queue === "followUp") {
        controls.append(button("Move to steering", () => queueAction("promote_queued_message", {message}, active)));
      }
      for (const control of controls.children) control.disabled = Boolean(active.queueRequest);
      row.append(elem("p", `${queue === "steering" ? "Steering" : "Follow-up"} · ${message || "[Image]"}`), controls);
      entries.push(row);
    }
  }
  if (liveSteered) {
    entries.push(elem("p", `${liveSteered} steering ${liveSteered === 1 ? "message is" : "messages are"} being delivered.`));
  }
  $("queue-entries").replaceChildren(...entries);
}

async function queueAction(action, data = {}, active = state.active) {
  if (!active || active !== state.active || active.queueRequest) return;
  setStatus("queue-status", "Waiting for OMP…");
  try {
    await sendAction(action, data, active, {queue: true});
  } catch (error) {
    if (state.active === active && error.status !== 401) setStatus("queue-status", error.message);
    else if (error.status === 401) throw error;
  }
}

function renderDraft() {
  const draft = state.active?.draft;
  $("message").value = draft?.text || "";
  $("send-mode").value = draft?.mode || "prompt";
  $("prompt-images").value = $("prompt-camera").value = "";
  renderAttachments();
  renderDraftSync();
}

function setDraftText(active, text, persist = true) {
  const draft = active.draft;
  if ($("message").value !== text) $("message").value = text;
  if (draft.text === text && (!persist || !draft.localOnly)) return;
  draft.text = text;
  draft.localOnly = !persist;
  draft.dirty = persist && draft.saved?.text !== text;
  queueDraftSave(active);
}

function renderDraftSync() {
  const draft = state.active?.draft;
  $("draft-conflict").hidden = !draft?.conflict;
  $("draft-use-host").disabled = $("draft-keep-local").disabled = Boolean(draft?.syncing);
  setStatus("draft-status", draft?.draftStatus);
}

function queueDraftSave(active) {
  const draft = active.draft;
  clearTimeout(draft.timer);
  if (!draft.saved || !draft.dirty || draft.syncing || draft.conflict || draft.unavailable) {
    if (state.active === active) renderDraftSync();
    return;
  }
  const device = state.device;
  draft.timer = window.setTimeout(() => {
    if (state.device === device) run(() => syncDraft(active, "save"));
  }, 650);
}

async function syncDraft(active, mode) {
  const draft = active.draft;
  if (!has("session_actions") || active.archived || draft.unavailable || draft.syncing) return;
  if (mode === "save" && (!draft.dirty || !draft.saved || draft.conflict)) return;
  const device = state.device;
  const path = `${sessionPath(active.id)}/draft`;
  draft.syncing = true;
  const text = draft.text;
  let followUp = false;
  let errorMessage = "";
  try {
    if (["read", "load-host", "keep-local"].includes(mode)) {
      const previous = draft.saved;
      const remote = await api(path);
      if (state.device !== device) return;
      draft.saved = remote;
      if ((mode === "load-host" && draft.text === text) || (!draft.dirty && !draft.localOnly)) {
        draft.text = remote.text;
        draft.localOnly = false;
      }
      draft.dirty = !draft.localOnly && draft.text !== remote.text;
      draft.conflict = draft.dirty && mode !== "keep-local" &&
        (draft.conflict || (previous ? previous.revision !== remote.revision : Boolean(remote.text)));
      if (state.active?.draft === draft) $("message").value = draft.text;
    }
    if ((mode === "save" || mode === "keep-local") && draft.dirty) {
      if (new TextEncoder().encode(draft.text).length > 128 * 1024) {
        errorMessage = "The host saves drafts up to 128 KiB.";
        return;
      }
      const saved = await api(path, "PATCH", {text: draft.text, expected: draft.saved.revision});
      if (state.device !== device) return;
      draft.saved = saved;
      draft.dirty = draft.text !== saved.text;
      draft.conflict = false;
    }
    followUp = true;
  } catch (error) {
    if (state.device !== device) return;
    if (error.status === 404) draft.unavailable = true;
    else if (error.status === 409) draft.conflict = true;
    else if (error.status === 401) throw error;
    else errorMessage = error.message;
  } finally {
    draft.syncing = false;
    if (state.device === device) {
      draft.draftStatus = errorMessage || (draft.conflict ?
        "Another client edited this draft. Your changes are still here." : "");
      if (state.active?.draft === draft) renderDraftSync();
      if (followUp) queueDraftSave(active);
    }
  }
}

function renderAttachments() {
  const draft = state.active?.draft;
  const files = draft?.files || [];
  $("attachments").replaceChildren(...files.map((file) => {
    const row = elem("li");
    const remove = button("Remove", () => {
      draft.files = draft.files.filter((selected) => selected !== file);
      draft.status = "";
      renderAttachments();
      $("prompt-images").focus();
    });
    remove.setAttribute("aria-label", `Remove ${file.name}`);
    row.append(elem("span", file.name), remove);
    return row;
  }));
  $("attachments").hidden = !files.length;
  $("prompt-images").disabled = $("take-photo").disabled = Boolean(draft?.preparingImages);
  $("send-prompt").disabled = Boolean(draft?.sending || draft?.preparingImages);
  setStatus("composer-status", draft?.status);
}

async function fitImage(file, budget) {
  if (file.size <= budget && imageTypes.includes(file.type)) return file;
  if (file.type === "image/gif") throw new Error("This GIF exceeds the available attachment size. Choose a smaller GIF.");
  const bitmap = await createImageBitmap(file);
  try {
    const canvas = document.createElement("canvas");
    const context = canvas.getContext("2d");
    const scale = Math.min(1, 1600 / Math.max(bitmap.width, bitmap.height));
    for (const [size, quality] of [[1, .82], [1, .65], [.75, .68], [.55, .64], [.38, .58]]) {
      canvas.width = Math.max(1, Math.round(bitmap.width * scale * size));
      canvas.height = Math.max(1, Math.round(bitmap.height * scale * size));
      context.drawImage(bitmap, 0, 0, canvas.width, canvas.height);
      const blob = await new Promise((resolve) => canvas.toBlob(resolve, "image/webp", quality));
      if (blob?.size && blob.size <= budget && blob.type === "image/webp") {
        return new File([blob], `${file.name.replace(/\.[^.]+$/, "") || "photo"}.webp`, {type: blob.type});
      }
    }
    throw new Error("This image cannot fit the available attachment size. Remove another image or choose a smaller one.");
  } finally {
    bitmap.close();
  }
}

async function addPromptImages(input) {
  const draft = state.active?.draft;
  const selected = [...input.files];
  input.value = "";
  if (!draft || draft.preparingImages || !selected.length) return;
  const camera = input.id === "prompt-camera";
  if (draft.files.length + selected.length > maxImages) {
    draft.status = "Attach up to four images.";
  } else if (selected.some((file) => !file.size || file.size > 24 * 1024 * 1024 ||
      !(imageTypes.includes(file.type) || camera && file.type.startsWith("image/")))) {
    draft.status = "Choose PNG, JPEG, GIF, or WebP images up to 24 MiB each.";
  } else {
    const bytes = (files) => files.reduce((sum, file) => sum + file.size, 0);
    let remaining = maxImageBytes - bytes(draft.files);
    const needsConversion = bytes(selected) > remaining || selected.some((file) => !imageTypes.includes(file.type));
    if (!needsConversion) {
      draft.files = draft.files.concat(selected);
      draft.status = "";
    } else {
      draft.preparingImages = true;
      draft.status = "Preparing images…";
      renderAttachments();
      try {
        const prepared = [];
        let remainingStills = selected.filter((file) => file.type !== "image/gif").length;
        remaining -= bytes(selected.filter((file) => file.type === "image/gif"));
        for (const file of selected) {
          const budget = file.type === "image/gif" ? file.size : Math.floor(remaining / remainingStills--);
          const result = await fitImage(file, budget);
          if (file.type !== "image/gif") remaining -= result.size;
          prepared.push(result);
        }
        if (bytes(draft.files) + bytes(prepared) > maxImageBytes) {
          throw new Error("Attached images must total 680 KiB or less.");
        }
        draft.files = draft.files.concat(prepared);
        draft.status = "Images prepared for OMP.";
      } catch (error) {
        draft.status = error instanceof DOMException ? "Could not decode this image. Choose a JPEG, PNG, or WebP photo." : error.message;
      } finally {
        draft.preparingImages = false;
      }
    }
  }
  if (state.active?.draft === draft) renderAttachments();
}

function readImage(file) {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onerror = () => reject(new Error(`Could not read ${file.name}.`));
    reader.onload = () => resolve({
      type: "image", mimeType: file.type, data: reader.result.split(",", 2)[1],
    });
    reader.readAsDataURL(file);
  });
}

async function submitPrompt() {
  const active = state.active;
  if (!hasExecutionRoot(active) || active.archived || !has("session_actions") || active.draft.sending || active.draft.preparingImages) return;
  const draft = active.draft;
  const submission = {text: draft.text, files: draft.files, epoch: active.epoch};
  if (!submission.text.trim() && !submission.files.length) {
    draft.status = "Enter a message or attach an image.";
    renderAttachments();
    return;
  }
  const mode = draft.mode;
  draft.sending = true;
  draft.status = "";
  renderAttachments();
  try {
    const images = await Promise.all(submission.files.map(readImage));
    if (state.active !== active) {
      draft.sending = false;
      return;
    }
    const data = {message: submission.text, ...(images.length ? {images} : {})};
    if (new TextEncoder().encode(JSON.stringify(data)).length > maxActionBytes) {
      throw new Error("The message and images exceed OMP’s 1 MiB frame limit.");
    }
    await sendAction(mode, data, active, {submission});
  } catch (error) {
    if (draft.submission === submission) draft.submission = null;
    draft.sending = false;
    if (error.status === 401) throw error;
    draft.status = error.message;
    if (state.active?.draft === draft) renderAttachments();
  }
}

function finishPrompt(active, submission, response) {
  const draft = active.draft;
  draft.submission = null;
  draft.sending = false;
  draft.status = response.success === false ? response.error || "OMP rejected the message." : "";
  if (response.success !== false && draft.text === submission.text && draft.files === submission.files) {
    setDraftText(active, "", !draft.localOnly);
    draft.files = [];
  }
  renderAttachments();
}

const renderedMessages = new WeakMap();
const renderedToolCalls = new WeakMap();
const markdown = globalThis.markdownit?.({html: false, linkify: false, typographer: false});
const assistantState = new WeakMap();
const deferredMarkdown = new Map();

if (markdown) {
  markdown.validateLink = (value) => {
    if (!/^https?:\/\//i.test(value)) return false;
    try {
      const url = new URL(value);
      return !url.username && !url.password;
    } catch { return false; }
  };
  markdown.renderer.rules.link_open = (tokens, index, options, _env, renderer) => {
    tokens[index].attrSet("target", "_blank");
    tokens[index].attrSet("rel", "noopener noreferrer");
    return renderer.renderToken(tokens, index, options);
  };
  markdown.renderer.rules.image = (tokens, index) => markdown.utils.escapeHtml(tokens[index].content);
}

function updateMessageText(text, content) {
  if (content !== text.data) {
    if (content.startsWith(text.data)) text.appendData(content.slice(text.length));
    else text.data = content;
  }
}

function showPlainAssistant(output, content) {
  const paragraph = output.firstElementChild;
  if (output.children.length === 1 && paragraph.tagName === "P" && paragraph.childNodes.length === 1 &&
      paragraph.firstChild.nodeType === Node.TEXT_NODE) {
    updateMessageText(paragraph.firstChild, content);
  } else {
    const plain = elem("p");
    plain.append(document.createTextNode(content));
    output.replaceChildren(plain);
  }
}

function selectionIn(output) {
  const selection = document.getSelection();
  return selection && !selection.isCollapsed && selection.containsNode(output, true);
}

document.addEventListener("selectionchange", () => {
  for (const [output, html] of deferredMarkdown) {
    if (!output.isConnected || !selectionIn(output)) {
      deferredMarkdown.delete(output);
      if (output.isConnected) output.innerHTML = html;
    }
  }
});

function renderAssistant(output, content, streaming) {
  const previous = assistantState.get(output);
  if (previous?.content === content && previous.streaming === streaming) return;
  assistantState.set(output, {content, streaming});
  deferredMarkdown.delete(output);
  // shortcut: large messages remain fully readable as plain text, revisit with worker-based rendering.
  const html = !streaming && markdown && content.length <= 128 * 1024 ? markdown.render(content) : "";
  if (!html || html === `<p>${markdown.utils.escapeHtml(content)}</p>\n`) {
    showPlainAssistant(output, content);
  } else if (selectionIn(output)) {
    showPlainAssistant(output, content);
    deferredMarkdown.set(output, html);
  } else output.innerHTML = html;
}

function renderMessages(list, rows) {
  const previous = renderedMessages.get(list) || new Map();
  const current = new Map();
  for (const row of rows) {
    const content = blockText(row);
    if (!content && !row.tools?.length && !row.result) continue;
    let article = previous.get(row);
    if (!article) {
      article = elem("article");
      article.className = row.role === "user" ? "message user" : "message";
      const output = elem(row.role === "assistant" ? "div" : row.result ? "pre" : "p");
      if (row.role === "assistant") output.className = "message-markdown";
      else output.append(document.createTextNode(""));
      const body = row.result ? elem("details") : output;
      if (row.result) body.append(elem("summary", "Output"), output);
      article.append(elem("strong"), body, elem("div"));
    }
    const [name, failed] = row.result || [];
    const title = row.result ? [name || "Tool result", typeof failed === "boolean" ? failed ? "Failed" : "Completed" : ""].filter(Boolean).join(" · ") :
      row.role === "assistant" ? "OMP" : row.role === "user" ? "You" :
      row.role === "fileMention" ? "Referenced files" : row.role || "Message";
    const [header, body, calls] = article.children;
    if (header.textContent !== title) header.textContent = title;
    body.hidden = !content;
    if (row.role === "assistant") renderAssistant(body, content, Boolean(row.streaming));
    else updateMessageText((row.result ? body.lastChild : body).firstChild, content);
    if (row.tools !== renderedToolCalls.get(article)) {
      for (const [index, tool] of (row.tools || []).entries()) {
        let detail = calls.children[index];
        if (!detail) {
          detail = elem("details");
          detail.append(elem("summary"), elem("pre"));
          calls.append(detail);
        }
        const title = tool.name ? `Tool call · ${tool.name}` : "Tool call";
        const args = JSON.stringify(tool.arguments ?? {}, null, 2);
        if (detail.firstChild.textContent !== title) detail.firstChild.textContent = title;
        if (detail.lastChild.textContent !== args) detail.lastChild.textContent = args;
      }
      while (calls.children.length > (row.tools?.length || 0)) calls.lastChild.remove();
      renderedToolCalls.set(article, row.tools);
    }
    current.set(row, article);
  }
  for (const [row, article] of previous) if (!current.has(row)) {
    deferredMarkdown.delete(article.children[1]);
    article.remove();
  }
  let next = list.firstChild;
  for (const article of current.values()) {
    if (article === next) next = next.nextSibling;
    else list.insertBefore(article, next);
  }
  renderedMessages.set(list, current);
}

function renderEventLog() {
  if ($("event-details").open) {
    $("events").textContent = (state.active?.events || []).map((row) =>
      `#${row.seq} ${JSON.stringify(row.event)}`).join("\n");
  }
}

function renderDialogs(active) {
  const container = $("extensions");
  const dialogs = has("session_actions") ? active?.dialogs : null;
  for (const child of [...container.children]) if (!dialogs?.has(child.dataset.id)) child.remove();
  if (dialogs) for (const dialog of dialogs.values()) {
    if (![...container.children].some((child) => child.dataset.id === dialog.id)) {
      container.append(makeDialog(active, dialog));
    }
  }
  container.hidden = !container.children.length;
}

function addFormFields(form, html) {
  // Parse inert markup and rebuild native controls so extension scripts and attributes never run.
  const source = elem("template");
  source.innerHTML = typeof html === "string" ? html : "";
  const labels = new Map([...source.content.querySelectorAll("label[for]")]
    .map((label) => [label.htmlFor, label.textContent.trim()]));
  const inputTypes = ["text", "password", "email", "number", "checkbox", "radio", "hidden", "search", "tel", "url", "date", "time"];
  for (const original of source.content.querySelectorAll("input[name], textarea[name], select[name]")) {
    if (original.matches(":disabled") || (original.tagName === "INPUT" && !inputTypes.includes(original.type))) continue;
    const input = elem(original.tagName.toLowerCase());
    input.name = original.name;
    input.required = original.required;
    if (input.tagName === "INPUT") {
      input.type = original.type;
      input.checked = original.checked;
      if (input.type === "number") {
        input.min = original.min;
        input.max = original.max;
        // OMP validates numeric bounds and accepts fractional values without a step constraint.
        input.step = "any";
      } else if (original.hasAttribute("pattern")) {
        input.pattern = original.pattern;
      }
    }
    if (input.tagName === "SELECT") {
      input.multiple = original.multiple;
      for (const option of original.options) {
        const native = new Option(option.text, option.value, option.defaultSelected, option.selected);
        native.disabled = option.matches(":disabled");
        input.add(native);
      }
    } else {
      input.value = original.value;
      input.placeholder = original.placeholder;
      input.readOnly = original.readOnly;
      for (const constraint of ["minlength", "maxlength"]) {
        if (original.hasAttribute(constraint)) input.setAttribute(constraint, original.getAttribute(constraint));
      }
    }
    const label = elem("label", original.getAttribute("aria-label") || labels.get(original.id) ||
      original.closest("label")?.textContent.trim() || original.name);
    label.append(input);
    form.append(input.type === "hidden" ? input : label);
  }
  return [...form.elements].some((field) => field.name);
}

function makeDialog(active, dialog) {
  const form = elem("form");
  form.className = "extension";
  form.dataset.id = dialog.id;
  const response = (data) => sendAction("extension_ui_response", {id: dialog.id, ...data}, active);
  const heading = elem("h2", dialog.title || "Extension request");
  form.append(heading);
  if (dialog.message) form.append(elem("p", dialog.message));
  const controls = elem("div");
  controls.className = "actions";
  if (dialog.method === "confirm") {
    controls.append(button("Confirm", () => response({confirmed: true})), button("Decline", () => response({confirmed: false})));
  } else {
    let answer;
    if (dialog.method === "form") {
      if (addFormFields(form, dialog.html)) {
        answer = () => {
          const fields = new FormData(form);
          return {data: Object.fromEntries([...new Set(fields.keys())].map((key) => {
            const values = fields.getAll(key);
            return [key, values.length === 1 ? values[0] : values];
          }))};
        };
      } else {
        form.append(elem("p", "This form has no supported browser fields."));
      }
    } else if (dialog.method === "ask") {
      const questions = (dialog.questions || []).map((question) => {
        const field = document.createElement("fieldset");
        field.append(elem("legend", question.question || question.title || "Choose an option"));
        const input = elem("select");
        input.setAttribute("aria-label", question.question || question.title || "Options");
        input.multiple = Boolean(question.multi);
        input.required = true;
        options(input, (question.options || []).map((item) => [item.label || item, item.label || item]), "");
        field.append(input);
        form.append(field);
        return [question, input];
      });
      answer = () => ({answers: questions.map(([question, input]) => ({
        id: question.id, selectedOptions: [...input.selectedOptions].map(({value}) => value),
      }))});
    } else {
      const input = elem(dialog.method === "select" ? "select" : dialog.method === "editor" ? "textarea" : "input");
      input.setAttribute("aria-label", dialog.title || "Response");
      if (dialog.method === "select") options(input, (dialog.options || []).map((value) => [value, value]), "");
      else {
        input.value = dialog.prefill || "";
        input.placeholder = dialog.placeholder || "";
        if (dialog.secret && input instanceof HTMLInputElement) input.type = "password";
      }
      form.append(input);
      answer = () => ({value: input.value});
    }
    if (answer) {
      const submit = elem("button", "Reply");
      submit.type = "submit";
      form.addEventListener("submit", (event) => {
        event.preventDefault();
        if (!submit.disabled) run(() => response(answer()), submit);
      });
      controls.append(submit);
    }
  }
  controls.append(button("Cancel", () => response({cancelled: true})));
  form.append(controls);
  return form;
}

function resetSessionHistory() {
  $("session-history").open = false;
  renderMessages($("history-transcript"), []);
  for (const id of ["history-entries", "tree-entry"]) $(id).replaceChildren();
  for (const id of ["history-transcript", "history-entries", "history-pages", "history-tree"]) $(id).hidden = true;
  setStatus("history-status");
}

function renderHistoryControls(active) {
  const busy = Boolean(active?.historyRequest || state.forks.has(active?.id));
  const writable = has("session_actions") && hasExecutionRoot(active);
  const saved = canViewSavedHistory(active);
  const readable = saved || (active?.attached && (writable || canViewHistory(active)) && !active.archived);
  $("load-transcript").hidden = !readable;
  $("load-transcript").textContent = saved ? "Load saved transcript" : "Load transcript";
  $("load-transcript").disabled = busy;
  $("export-session").hidden = !writable;
  for (const id of ["load-entries", "load-tree", "fork-session"]) {
    $(id).disabled = busy;
    $(id).hidden = !writable || Boolean(active?.archived);
  }
  const entry = $("tree-entry").value;
  $("navigate-tree").hidden = $("fork-entry").hidden = !writable;
  $("navigate-tree").disabled = $("fork-entry").disabled = !writable || busy || !entry;
  $("history-previous").disabled = !readable || busy || !active?.historyIndex;
  $("history-next").disabled = !readable || busy || !active?.pageCursors[active.historyIndex + 1];
}

async function requestHistory(action, data = {}, index = 0, flatTree = false) {
  const active = state.active;
  if (!active || active.historyRequest || state.forks.has(active.id)) return;
  const saved = action === "get_messages_page" && canViewSavedHistory(active);
  if (!has("session_actions") && !saved && !(action === "get_messages_page" && canViewHistory(active))) return;
  setStatus("history-status", "Waiting for OMP…");
  try {
    if (saved) {
      const id = crypto.randomUUID();
      active.historyRequest = id;
      renderHistoryControls(active);
      try {
        const result = await api(`${sessionPath(active.id)}/saved-history`, "POST", data);
        if (state.active === active) handleHistoryResponse(active, {history: {index}},
          {id, command: action, success: true, data: result});
      } finally {
        if (active.historyRequest === id) active.historyRequest = null;
        if (state.active === active) renderHistoryControls(active);
      }
    } else await sendAction(action, data, active, {history: {index, flatTree}});
  } catch (error) {
    if (state.active === active && error.status !== 401) setStatus("history-status", error.message);
    else throw error;
  }
}

function changeHistoryPage(offset) {
  const active = state.active;
  const index = active.historyIndex + offset;
  const cursor = active.pageCursors[index];
  if (cursor === undefined) return;
  return requestHistory("get_messages_page", {...(cursor ? {cursor} : {}), limit: 50}, index);
}

function historyEntryLabel(entry, label) {
  const row = wireMessage(entry.message || {});
  const preview = (blockText(row) || row.tools.map(({name}) => name).join(", "))
    .replace(/\s+/g, " ").trim().slice(0, 120);
  return [label, entry.message?.role || entry.type, preview].filter(Boolean).join(" · ");
}

function showTree(tree, leafId) {
  const stack = [...tree].reverse().map((node) => ({node, depth: 0}));
  const rows = [];
  while (stack.length) {
    const {node, depth} = stack.pop();
    if (node.entry?.id) {
      const prefix = depth ? `${"  ".repeat(Math.min(depth, 12))}↳ ` : "";
      rows.push([node.entry.id, prefix + historyEntryLabel(node.entry, node.label)]);
    }
    for (let i = node.children.length - 1; i >= 0; i--) {
      stack.push({node: node.children[i], depth: depth + 1});
    }
  }
  options($("tree-entry"), rows, leafId, "No tree entries");
  $("history-tree").hidden = false;
}

function showFlatTree(entries, leafId) {
  const nodes = new Map(entries.map((entry) => [entry.id, {entry, children: []}]));
  const tree = [];
  for (const node of nodes.values()) {
    const parent = nodes.get(node.entry.parentId);
    if (parent) parent.children.push(node);
    else tree.push(node);
  }
  showTree(tree, leafId);
}

function handleHistoryResponse(active, request, event) {
  if (event.id !== active.historyRequest) return;
  active.historyRequest = null;
  const data = event.data;
  if (event.success === false) {
    if (event.command === "fork") state.forks.delete(active.id);
    if (event.command === "get_messages_page" && event.code === "stale_cursor" && request.history.index > 0) {
      run(() => requestHistory("get_messages_page", {limit: 50}));
    } else if (event.command === "get_tree") {
      run(() => requestHistory("get_entries", {}, 0, true));
    } else {
      setStatus("history-status", event.error || "OMP rejected the history request.");
    }
  } else if (event.command === "get_messages_page" || event.command === "get_messages") {
    const messages = data?.messages || data || [];
    const index = request.history.index;
    const paged = event.command === "get_messages_page";
    active.historyIndex = index;
    active.pageCursors.length = index + 1;
    if (data?.nextCursor) active.pageCursors[index + 1] = data.nextCursor;
    renderMessages($("history-transcript"), messages.map(wireMessage));
    $("history-transcript").hidden = false;
    $("history-transcript").scrollTop = 0;
    $("history-pages").hidden = !paged || !(index || data?.nextCursor);
    const count = data?.totalMessages ?? messages.length;
    const saved = data?.source === "saved" ? "Saved transcript · " : "";
    setStatus("history-status", count ? (paged ? `${saved}Page ${index + 1} · ${count} messages` :
      `${count} messages`) : "No messages.");
  } else if (event.command === "get_entries") {
    const entries = data?.entries || [];
    if (request.history.flatTree) {
      showFlatTree(entries, data?.leafId);
    } else {
      $("history-entries").replaceChildren(...entries.map((entry) =>
        elem("li", historyEntryLabel(entry, entry.id === data.leafId ? "Current entry" : ""))));
      $("history-entries").hidden = !entries.length;
    }
    setStatus("history-status", entries.length ? `${entries.length} entries` : "No history entries.");
  } else if (event.command === "get_tree") {
    showTree(data?.tree || [], data?.leafId);
    setStatus("history-status", data?.tree?.length ? "" : "No tree entries.");
  } else if (event.command === "navigate_tree") {
    if (data?.cancelled || data?.aborted) {
      setStatus("history-status", "Navigation cancelled.");
    } else {
      if (data?.editorText && !active.draft.text) setDraftText(active, data.editorText, false);
    }
  } else if (event.command === "fork") {
    if (data === false || data?.cancelled) {
      state.forks.delete(active.id);
      setStatus("history-status", "Fork cancelled.");
    } else {
      setStatus("history-status", "Waiting for the host to register the fork…");
    }
  }
  renderHistoryControls(active);
}

async function exportSession() {
  const active = state.active;
  if (!active || state.forks.has(active.id)) return;
  const file = await api(`${sessionPath(active.id)}/export`, "POST", {});
  if (state.active !== active) return;
  const url = URL.createObjectURL(new Blob([file.html], {type: "application/octet-stream"}));
  const link = elem("a");
  link.href = url;
  link.download = file.filename;
  link.click();
  window.setTimeout(() => URL.revokeObjectURL(url), 1000);
}

async function sendAction(action, data = {}, active = state.active, context = {}) {
  if (!active || active.archived || state.active !== active) return;
  if (!hasExecutionRoot(active)) throw new Error("This session’s original execution target is unavailable.");
  const uuid = crypto.randomUUID();
  const viewHistory = action === "get_messages_page" && !has("session_actions") && canViewHistory(active);
  const id = viewHistory ? `view-history:${uuid}` : uuid;
  active.pendingActions.set(id, {
    action, data: context.submission ? {} : data, ...context,
    ...(viewHistory ? {viewDeadline: performance.now() + 15000} : {}),
  });
  if (context.submission) {
    context.submission.id = id;
    active.draft.submission = context.submission;
  }
  if (context.queue) {
    active.queueRequest = id;
    renderQueue(active);
  }
  if (context.history) {
    active.historyRequest = id;
    if (action === "fork") state.forks.set(active.id, {id, epoch: active.epoch});
    renderHistoryControls(active);
  }
  if (active.pendingActions.size > 120) active.pendingActions.delete(active.pendingActions.keys().next().value);
  try {
    const route = `${sessionPath(active.id)}/${viewHistory ? "history-page" : "actions"}`;
    const reply = await api(route, "POST", viewHistory ? {id: uuid, ...data} : {id, action, data});
    if (!reply.accepted) throw new Error("The host did not accept the action.");
    if (!context.subagent && !context.restore && state.active === active && active.pendingActions.has(id)) {
      active.actionStatus = "Accepted. Waiting for OMP.";
      renderSession(false);
    }
  } catch (error) {
    active.pendingActions.delete(id);
    if (active.queueRequest === id) {
      active.queueRequest = null;
      if (state.active === active) renderQueue(active);
    }
    if (active.historyRequest === id) active.historyRequest = null;
    if (state.forks.get(active.id)?.id === id && error.status) state.forks.delete(active.id);
    if (state.active === active) renderHistoryControls(active);
    throw error;
  }
}

function applyMetadata(row) {
  const active = state.active;
  if (active?.id !== row.id) return;
  if ($("metadata-name").value === active.name) $("metadata-name").value = row.name;
  if ($("rename").value === active.name) $("rename").value = row.name;
  const restored = active.archived && !row.archived;
  if (row.archived) {
    active.attached = false;
    active.initialState = true;
    if (!active.archived) resetSessionHistory();
  }
  Object.assign(active, {name: row.name, pinned: row.pinned, archived: row.archived,
    cwd: row.cwd, environment: row.environment, omp_file: row.omp_file,
    root_registered: row.root_registered ?? active.root_registered, execution_block: row.execution_block ?? null});
  renderSession(false);
  if (restored) run(() => syncDraft(active, "read"));
}

async function updateMetadata(patch) {
  const active = state.active;
  if (!active || active.metadataBusy || !has("session_actions")) return;
  const device = state.device;
  active.metadataBusy = true;
  renderSession(false);
  try {
    if (patch.archived) await detachSession(active);
    const row = await api(sessionPath(active.id), "PATCH", patch);
    if (state.device !== device) return;
    state.sessions = state.sessions.map((session) => session.id === row.id ? row : session);
    state.sessions.sort((a, b) => Number(Boolean(a.archived)) - Number(Boolean(b.archived)) ||
      Number(Boolean(b.pinned)) - Number(Boolean(a.pinned)) || (b.updated || "").localeCompare(a.updated || ""));
    if (state.active === active) {
      active.status = row.status;
      if (patch.name === $("metadata-name").value.trim()) $("metadata-name").value = row.name;
    }
    applyMetadata(row);
    renderSessionList();
  } finally {
    active.metadataBusy = false;
    if (state.active === active) renderSession(false);
  }
}

async function detachSession(active) {
  await api(`${sessionPath(active.id)}/detach`, "POST", {});
  active.attached = false;
  active.contextUsage = null;
  active.queue = null;
  if (state.active === active) {
    resetSubagentPanel();
    renderQueue();
    renderSession(false);
  }
}

async function openSavedTerminal() {
  const active = state.active;
  if (!hasExecutionRoot(active) || active.archived || !hasSavedHistory(active) || active.attached !== false ||
      !has("terminal") || !has("session_actions") || !supports("terminal-resume")) return;
  const id = active.terminalHandoffId ||= crypto.randomUUID();
  let terminal;
  try {
    terminal = await api("/v1/terminals/resume", "POST", {id, session_id: active.id, cols: 80, rows: 24});
  } catch (error) {
    if (error.status >= 400 && error.status < 500) active.terminalHandoffId = null;
    throw error;
  }
  active.terminalHandoffId = null;
  if (active !== state.active || state.view !== "session" || !has("terminal") || !has("session_actions")) return;
  state.view = "terminal";
  renderView();
  saveNavigation();
  await terminalView?.open(terminal.id);
}

async function createWorktree() {
  const source = root();
  if (!source || !has("review_write")) return;
  const device = state.device;
  const path = `${rootPath()}/worktrees`;
  const id = state.worktreeRequests.get(path) || crypto.randomUUID();
  state.worktreeRequests.set(path, id);
  let row;
  try {
    row = await api(path, "POST", {id});
  } catch (error) {
    if (state.device === device && error.status >= 400 && error.status < 500) {
      state.worktreeRequests.delete(path);
    }
    throw error;
  }
  if (state.device !== device) return;
  state.worktreeRequests.delete(path);
  await refresh();
  if (state.device === device && state.view === "worktrees" &&
      state.workspace === row.workspace_id && state.root === source.id) {
    await selectRoot(row.workspace_id, row.root_id);
  }
}

async function removeWorktree(row) {
  if (!has("review_write")) return;
  const device = state.device;
  const path = `/v1/worktrees/${encode(row.id)}/cleanup`;
  const preview = await api(path, "POST", {});
  if (state.device !== device) return;
  if (preview.removed !== false || !preview.confirmation || preview.worktree?.id !== row.id) {
    throw new Error("The host did not return a cleanup preview for this worktree.");
  }
  const {path: location, environment, branch, merge_ref: mergeRef} = preview.worktree;
  if (!window.confirm(`Remove this worktree?\n${environment || "windows"} · ${location}\n${branch} · ${mergeRef}`)) return;
  const result = await api(path, "POST", {confirmation: preview.confirmation});
  if (result.removed !== true) throw new Error("The host did not confirm removal.");
  if (state.device === device) await refresh();
}

async function loadProject(view, stack = state.fileStack, line = 0) {
  if (view === "worktrees") {
    const request = ++state.projectRead;
    const rows = await api("/v1/worktrees");
    if (request !== state.projectRead) return;
    const entries = rows.filter((row) => row.workspace_id === state.workspace).map((row) => {
      const item = elem("li");
      item.append(button(row.path, () => selectRoot(row.workspace_id, row.root_id)));
      const details = elem("p", `${row.environment || "windows"} · ${row.branch} · ${row.merge_ref}`);
      details.className = "muted";
      item.append(details);
      if (has("review_write")) item.append(button("Remove worktree", () => removeWorktree(row)));
      return item;
    });
    $("worktree-list").replaceChildren(...(entries.length ? entries : [elem("li", "No worktrees in this workspace.")]));
    return;
  }
  if (!root()) return;
  const request = ++state.projectRead;
  if (view === "review") {
    const selected = state.fileReview?.file.path;
    const result = await api(`${rootPath()}/review`);
    if (request !== state.projectRead) return;
    renderReview(result);
    if (selected && result.files?.some(({path}) => path === selected)) await openReviewFile(selected);
    else clearFileReview();
  } else if (view === "files") {
    const path = stack.at(-1) || "";
    const target = root();
    resetFileEditor();
    resetFilePath();
    const result = await api(`${rootPath()}/files?${new URLSearchParams({path})}`);
    if (request !== state.projectRead || !has("files")) return;
    state.fileStack = stack;
    $("file-up").disabled = !stack.length;
    $("file-path").textContent = result.path || path || root().path;
    if (path && typeof result.text === "string") {
      const relative = result.path || path;
      $("file-path").textContent = target.environment === "windows"
        ? `${target.path.replace(/[\\/]+$/, "")}\\${relative}`.replaceAll("/", "\\")
        : `${target.environment}:${target.path.replace(/\/+$/, "")}/${relative.replaceAll("\\", "/")}`;
      $("file-copy-path").hidden = false;
      if (has("session_actions") && state.active && !state.active.archived &&
          (state.active.environment || "windows") === target.environment && result.omp_mention) {
        $("file-reference").dataset.mention = result.omp_mention;
        $("file-reference").hidden = false;
      }
    }
    $("file-text").hidden = typeof result.text !== "string";
    $("file-text").textContent = result.text || "";
    if (line && typeof result.text === "string") {
      const lines = result.text.split("\n");
      if (line <= lines.length) {
        const match = elem("mark", lines[line - 1] || " ");
        $("file-text").replaceChildren(lines.slice(0, line - 1).join("\n") + (line > 1 ? "\n" : ""), match,
          lines.length > line ? "\n" + lines.slice(line).join("\n") : "");
        match.scrollIntoView({block: "nearest"});
      }
    }
    if (path && typeof result.text === "string" && has("admin")) {
      state.previewFile = path;
      if (line) $("editor-line").value = String(line);
      $("file-editor").hidden = false;
    }
    $("file-entries").replaceChildren(...(result.entries || []).map((entry) => {
      const row = elem("li");
      row.append(button(entry.directory ? `${entry.name}/` : entry.name,
        () => loadProject("files", [...state.fileStack, entry.path])));
      return row;
    }));
  }
}

function resetFilePath() {
  $("file-path").textContent = "";
  $("file-copy-path").hidden = true;
  $("file-reference").hidden = true;
  delete $("file-reference").dataset.mention;
  setStatus("file-copy-status");
}

async function copyFilePath() {
  if (!has("files") || $("file-copy-path").hidden) return;
  const request = state.projectRead;
  let message = "Qualified path copied.";
  try {
    await navigator.clipboard.writeText($("file-path").textContent);
  } catch {
    message = "Clipboard unavailable. Select and copy the path above.";
  }
  if (state.projectRead === request && has("files")) setStatus("file-copy-status", message);
}

function resetFileEditor() {
  state.previewFile = "";
  $("file-editor").hidden = true;
  $("file-editor").reset();
  setStatus("editor-status");
}

async function openPreviewInEditor() {
  const path = state.previewFile;
  const target = root();
  const request = state.projectRead;
  if (!path || !has("admin") || !target) return;
  const line = $("editor-line").valueAsNumber;
  if (!Number.isInteger(line) || line < 1 || line > 0xffffffff) return;
  try {
    await api(`${rootPath()}/editor`, "POST", {path, line});
    if (state.projectRead === request && has("admin")) setStatus("editor-status", "Opened on the workstation.");
  } catch (error) {
    if (state.projectRead === request && error.status !== 401) setStatus("editor-status", error.message);
    else if (error.status === 401) throw error;
  }
}

function resetFileSearch() {
  state.searchRead++;
  $("file-search").open = false;
  $("file-search-form").reset();
  $("file-search-results").replaceChildren();
  setStatus("file-search-status");
}

async function searchFiles() {
  if (!root() || !has("files")) return;
  const q = $("file-search-query").value.trim();
  if (!q) return;
  const request = ++state.searchRead;
  $("file-search-results").replaceChildren();
  setStatus("file-search-status", "Searching…");
  try {
    const result = await api(`${rootPath()}/search?${new URLSearchParams({q})}`);
    if (request !== state.searchRead) return;
    $("file-search-results").replaceChildren(...result.matches.map(({path, line, text}) => {
      const match = button(`${path}:${line}`, () => {
        const parts = path.split(/[\\/]/);
        const stack = parts.map((_, index) => parts.slice(0, index + 1).join("/"));
        return loadProject("files", stack, line);
      });
      const snippet = elem("span", ` · ${text}`);
      snippet.className = "muted";
      match.append(snippet);
      return match;
    }));
    setStatus("file-search-status", result.truncated ? "Showing partial results." :
      result.matches.length ? "" : "No matches.");
  } catch (error) {
    if (error.status === 401) throw error;
    if (request === state.searchRead) setStatus("file-search-status", error.message);
  }
}

function clearFileReview() {
  state.fileReview = null;
  $("review-file").open = false;
  $("review-file").hidden = true;
  $("review-file-name").textContent = "File diff";
  $("review-file-actions").replaceChildren();
  $("review-file-diffs").replaceChildren();
}

function resetReview() {
  state.review = null;
  clearFileReview();
  for (const id of ["branch", "review-files", "git-status", "diff", "staged"]) $(id).replaceChildren();
  setStatus("review-status");
}

function renderReview(result) {
  state.review = result;
  $("branch").textContent = result.branch || result.error || "Detached HEAD";
  $("git-status").textContent = result.status || "Working tree clean";
  $("diff").textContent = result.diff || "No unstaged diff";
  $("staged").textContent = result.staged || "No staged diff";
  $("review-files").replaceChildren(...(result.files || []).map((file) => {
    const path = file.old_path ? `${file.old_path} → ${file.path}` : file.path;
    const status = `${file.index}${file.worktree}`.trim();
    const item = button(`${path} · ${status}${file.binary ? " · Binary" : ""}`, () => openReviewFile(file.path));
    item.setAttribute("aria-pressed", String(state.fileReview?.file.path === file.path));
    return item;
  }));
  if (state.fileReview) renderFileReview();
  if (result.truncated) setStatus("review-status", "Showing partial checkout changes.");
}

async function openReviewFile(path) {
  if (!has("review") || !root() || state.reviewBusy) return;
  const request = ++state.projectRead;
  clearFileReview();
  setStatus("review-status", "Loading file diff…");
  try {
    const result = await api(`${rootPath()}/review/file?${new URLSearchParams({path})}`);
    if (request !== state.projectRead || !has("review")) return;
    state.fileReview = result;
    renderReview(state.review);
    $("review-file").open = true;
    setStatus("review-status", result.truncated ? "This file diff is partial." : "");
  } catch (error) {
    if (error.status === 401) throw error;
    if (request === state.projectRead) setStatus("review-status", error.message);
  }
}

function reviewButton(label, kind, file, hunk) {
  const control = button(label, () => updateReview(kind, file, hunk));
  control.disabled = state.reviewBusy;
  return control;
}

function diffBlocks(patch) {
  const blocks = [{lines: []}];
  for (const line of patch.replace(/\r?\n$/, "").split(/\r?\n/)) {
    if (line.startsWith("@@ ")) blocks.push({header: line, lines: []});
    else blocks.at(-1).lines.push(line);
  }
  return blocks;
}

function splitDiff(lines) {
  const grid = elem("div");
  grid.className = "diff-split";
  grid.setAttribute("role", "group");
  grid.setAttribute("aria-label", "Before and after");
  const cell = (text, kind) => {
    const node = elem("code", text || " ");
    if (kind) node.className = `diff-${kind}`;
    return node;
  };
  let before = [], after = [];
  const flush = () => {
    for (let i = 0; i < Math.max(before.length, after.length); i++) {
      grid.append(cell(before[i] || "", before[i] === undefined ? "" : "remove"),
        cell(after[i] || "", after[i] === undefined ? "" : "add"));
    }
    before = [];
    after = [];
  };
  for (const line of lines) {
    if (line.startsWith("-")) before.push(line.slice(1));
    else if (line.startsWith("+")) after.push(line.slice(1));
    else {
      flush();
      grid.append(cell(line.replace(/^ /, "")), cell(line.replace(/^ /, "")));
    }
  }
  flush();
  return grid;
}

function renderFileReview() {
  const review = state.fileReview;
  if (!review) return;
  const {file, hunks = []} = review;
  const writable = Boolean(has("review_write") && review.token &&
    ![file.index, file.worktree].includes("U") &&
    !["DD", "AA"].includes(file.index + file.worktree));
  const canDiscard = writable && !review.truncated && ["M", "D", "T"].includes(file.worktree);
  const controls = $("review-file-actions");
  controls.replaceChildren();
  if (writable && file.worktree !== " ") controls.append(reviewButton("Stage file", "stage", review));
  if (writable && ![" ", "?"].includes(file.index)) controls.append(reviewButton("Unstage file", "unstage", review));
  if (canDiscard) controls.append(reviewButton("Discard file changes", "discard", review));
  const diffs = $("review-file-diffs");
  diffs.replaceChildren();
  $("review-file-name").textContent = file.path;
  $("review-file").hidden = false;
  const split = $("review-layout").value === "split";
  if (split && (review.diff || review.staged)) {
    const legend = elem("div");
    legend.className = "diff-legend";
    legend.append(elem("span", "Before"), elem("span", "After"));
    diffs.append(legend);
  }
  for (const [side, title, patch] of [["worktree", "Unstaged", review.diff], ["index", "Staged", review.staged]]) {
    if (!patch) continue;
    diffs.append(elem("h2", title));
    const available = hunks.filter((hunk) => hunk.side === side);
    let index = 0;
    for (const block of diffBlocks(patch)) {
      if (block.header) diffs.append(elem("p", block.header));
      const body = split && block.header ? splitDiff(block.lines) : elem("pre", block.lines.join("\n"));
      body.tabIndex = 0;
      diffs.append(body);
      if (!block.header) continue;
      const hunk = available[index++];
      if (!writable || review.truncated || hunk?.header !== block.header) continue;
      const actions = elem("div");
      actions.className = "actions";
      actions.append(side === "index" ? reviewButton("Unstage hunk", "unstage", review, hunk) :
        reviewButton("Stage hunk", "stage", review, hunk));
      if (side === "worktree" && canDiscard) actions.append(reviewButton("Discard hunk", "discard", review, hunk));
      diffs.append(actions);
    }
  }
  if (!diffs.childElementCount) diffs.append(elem("p", file.binary ? "Binary file." : "No text diff."));
}

async function updateReview(kind, review, hunk) {
  if (!has("review_write") || state.reviewBusy || state.fileReview !== review) return;
  const {file: {path}, token} = review;
  if (kind === "discard" && !window.confirm(`Discard ${hunk ? "this hunk" : "unstaged changes"} in “${path}” on the host?`)) return;
  const request = ++state.projectRead;
  const target = rootPath();
  const device = state.device;
  const stillReviewing = () => state.device === device && state.view === "review" && has("review") && rootPath() === target;
  state.reviewBusy = true;
  renderFileReview();
  try {
    const body = {kind, path, token, ...(hunk ? {hunk: hunk.id} : {}), ...(kind === "discard" ? {confirmed: true} : {})};
    const result = await api(`${target}/review`, "POST", body);
    if (request !== state.projectRead || !stillReviewing()) return;
    state.reviewBusy = false;
    renderReview(result);
    if (result.files?.some((entry) => entry.path === path)) await openReviewFile(path);
    else clearFileReview();
    if (stillReviewing()) setStatus("review-status", "Change applied.");
  } catch (error) {
    if (error.status === 401) throw error;
    if (request !== state.projectRead) return;
    if (error.status === 409) {
      state.reviewBusy = false;
      await loadProject("review");
    }
    if (stillReviewing()) setStatus("review-status", error.message);
  } finally {
    state.reviewBusy = false;
    if (state.fileReview) renderFileReview();
  }
}

function resetAdminPanels() {
  state.adminEpoch++;
  state.engineBusy = false;
  resetManagement();
  resetProviders();
  resetRelease();
  resetFileEditor();
  resetEngine();
  resetTrustedControls();
}

function resetProviders() {
  state.providerRead++;
  state.providerAccountsRead++;
  $("provider-account-id").value = "";
  $("provider-account-discovery").replaceChildren();
  state.providerDiscoveryRoot = null;
  renderSelectedProviderLogin();
  clearProviderAccounts();
  setStatus("provider-accounts-status");
  state.providerLoginRequest = null;
  $("provider-login-target").textContent = "";
  state.providerCatalog = null;
  $("provider-form").reset();
  renderProviderFormOptions();
  $("provider-form").hidden = $("providers-catalog").hidden = true;
  $("provider-remove").hidden = true;
  $("provider-models").replaceChildren();
  $("providers-target").textContent = "";
  setStatus("providers-status");
}

function renderProviders(result) {
  const selected = $("provider-models").value;
  state.providerCatalog = result;
  $("providers-target").textContent = [root()?.environment || "windows", result.agent_dir].filter(Boolean).join(" · ");
  const models = result.models || [];
  options($("provider-models"), models.map(({selector}) => [selector, selector]), selected, "No models");
  $("provider-check").disabled = !models.length;
  $("provider-form").hidden = $("providers-catalog").hidden = false;
  const custom = models.find(({provider}) => provider === result.custom_provider_id);
  $("provider-remove").hidden = !(result.custom || custom);
  $("provider-discovery-controls").hidden = !supports("provider-discovery");
  if (result.custom) {
    $("provider-model").value = result.custom.model_id;
    $("provider-context").value = result.custom.context_window ?? "";
    $("provider-tokens").value = result.custom.max_tokens ?? "";
    $("provider-discover").checked = result.custom.discover_models;
    $("provider-no-auth").checked = result.custom.no_auth;
  }
  renderProviderFormOptions();
}

function renderProviderFormOptions() {
  const key = $("provider-key");
  key.disabled = $("provider-no-auth").checked;
  key.required = !key.disabled;
  if (key.disabled) key.value = "";
  const model = $("provider-model");
  model.required = !(supports("provider-discovery-only") && $("provider-discover").checked);
  const hasLimits = model.required || Boolean(model.value.trim());
  $("provider-fallback-limits").hidden = !hasLimits;
  $("provider-context").disabled = $("provider-tokens").disabled = !hasLimits;
}

function providerTarget() {
  return {workspace_id: state.workspace, root_id: state.root};
}

function renderProviderLogin() {
  const target = root();
  const visible = Boolean(target && has("admin") && has("terminal") && supports("provider-login"));
  $("provider-login-panel").hidden = !visible;
  $("provider-login-target").textContent = visible ?
    [target.environment || "windows", target.path].join(" · ") : "";
  $("provider-accounts-panel").hidden = !(target && has("admin") && supports("provider-accounts"));
  renderSelectedProviderLogin();
}

function discoveredSignInProvider() {
  const target = root();
  const reviewed = state.providerDiscoveryRoot;
  if (!target || !reviewed || reviewed.path !== target.path || reviewed.environment !== target.environment) return;
  const provider = $("provider-account-id").value.trim();
  return [...$("provider-account-discovery").options].find(item => item.value === provider && item.dataset.available === "true")?.value;
}

function renderSelectedProviderLogin() {
  $("provider-account-sign-in").hidden = !(has("admin") && has("terminal") && supports("provider-login-target") && discoveredSignInProvider());
}

function clearProviderAccounts() {
  state.providerAccountRoot = null;
  $("provider-account-selection").replaceChildren();
  $("provider-account-remove").disabled = true;
}

async function providerAccounts(action) {
  const rootAtRequest = root();
  if (!rootAtRequest || !has("admin") || !supports("provider-accounts")) return;
  const provider = $("provider-account-id").value.trim();
  const selection = $("provider-account-selection");
  const selected = selection.selectedOptions[0];
  const body = {...providerTarget(), action};
  if (action !== "providers") {
    if (!provider) throw new Error("Enter the provider ID.");
    body.provider = provider;
  }
  if (action === "remove") {
    if (!selected?.value || !selected.dataset.revision) return;
    const reviewed = state.providerAccountRoot;
    if (reviewed?.path !== rootAtRequest.path || reviewed.environment !== rootAtRequest.environment) {
      clearProviderAccounts();
      throw new Error("The provider root changed. Refresh and review the account again.");
    }
    const target = [rootAtRequest.environment || "windows", rootAtRequest.path].join(" · ");
    if (!window.confirm(`Remove “${selected.textContent}” from ${provider}? OMP may also disconnect the upstream account.\n\n${target}`)) return;
    body.credential_id = Number(selected.value);
    body.revision = selected.dataset.revision;
    body.confirmed = true;
    body.expected_path = reviewed.path;
    body.expected_environment = reviewed.environment;
  }
  const request = ++state.providerAccountsRead;
  clearProviderAccounts();
  setStatus("provider-accounts-status", action === "remove" ? "Removing stored credential…" : "Loading OMP account metadata…");
  try {
    const result = await api("/v1/providers/accounts", "POST", body, 60000);
    if (request !== state.providerAccountsRead || !has("admin")) return;
    let status = "";
    if (action === "providers") {
      state.providerDiscoveryRoot = rootAtRequest;
      $("provider-account-discovery").replaceChildren(...result.providers.map(item => {
        const choice = new Option(item.name, item.id);
        choice.dataset.available = String(item.available);
        return choice;
      }));
      renderSelectedProviderLogin();
    } else if (action === "list") {
      state.providerAccountRoot = rootAtRequest;
      options(selection, result.accounts.map(item => [String(item.credentialId), item.label]), "", "No stored accounts");
      result.accounts.forEach((item, index) => {
        if (item.revision) selection.options[index].dataset.revision = item.revision;
      });
      $("provider-account-remove").disabled = !selection.selectedOptions[0]?.dataset.revision;
    } else if (result.removed) {
      status = "OMP removed the stored credential. Refresh the account and model lists.";
      if (result.disconnect_failed) status += " The provider could not confirm disconnection.";
      if (result.still_authenticated) status += " Another credential source is still available.";
    } else {
      throw new Error("OMP did not confirm credential removal.");
    }
    setStatus("provider-accounts-status", status);
  } catch (error) {
    if (error.status === 401) throw error;
    if (request === state.providerAccountsRead) setStatus("provider-accounts-status", error.message);
  }
}

async function openProviderLogin(provider) {
  const executionRoot = root();
  if (!executionRoot || !has("admin") || !has("terminal") || !supports("provider-login")) return;
  const target = providerTarget();
  const device = state.device;
  if (state.providerLoginRequest?.provider !== provider) state.providerLoginRequest = null;
  const request = state.providerLoginRequest ||= {id: crypto.randomUUID(), provider};
  const reviewed = provider ? {provider, expected_path: executionRoot.path, expected_environment: executionRoot.environment} : {};
  let terminal;
  try {
    terminal = await api("/v1/terminals/provider-login", "POST", {id: request.id, ...target, ...reviewed, cols: 80, rows: 24});
  } catch (error) {
    if (state.providerLoginRequest === request && error.status >= 400 && error.status < 500) {
      state.providerLoginRequest = null;
    }
    throw error;
  }
  if (state.providerLoginRequest !== request) return;
  state.providerLoginRequest = null;
  if (state.device !== device || state.view !== "providers" || !has("admin") || !has("terminal")) return;
  state.view = "terminal";
  renderView();
  saveNavigation();
  await terminalView?.open(terminal.id);
}

async function loadProviders() {
  if (!has("admin") || !root() || state.providerBusy) return;
  const request = ++state.providerRead;
  if (!state.providerCatalog) $("providers-target").textContent = root().environment || "windows";
  setStatus("providers-status", "Loading model catalog…");
  try {
    const result = await api(`/v1/providers?${new URLSearchParams(providerTarget())}`, "GET", undefined, 45000);
    if (request !== state.providerRead || !has("admin")) return;
    renderProviders(result);
    setStatus("providers-status");
  } catch (error) {
    if (error.status === 401) throw error;
    if (request === state.providerRead) setStatus("providers-status", error.message);
  }
}

async function changeProvider(operation) {
  if (!has("admin") || !root() || !state.providerCatalog || state.providerBusy) return;
  const check = operation === "check";
  const remove = operation === "remove";
  const target = providerTarget();
  const model = $("provider-models").value;
  if (check && !model) return;
  const noAuth = $("provider-no-auth").checked;
  const discovery = $("provider-discover").checked;
  const choice = check ? `Send a small OMP request to “${model}”? Provider charges may apply.` :
    remove ? "Remove the GUI-owned provider from the selected OMP profile?" :
      `Save the custom provider ${noAuth ? "without an API key" : "with the new API key"}?${discovery ? " OMP will request the model list from this endpoint." : ""}`;
  const accepted = window.confirm(choice + `\n\n${$("providers-target").textContent}`);
  const key = operation === "save" && accepted ? $("provider-key").value : "";
  $("provider-key").value = "";
  if (!accepted) return;
  const request = ++state.providerRead;
  state.providerBusy = true;
  let body = {...target, confirmed: true};
  const form = $("provider-form");
  form.inert = true;
  try {
    if (check) body.model = model;
    else if (!remove) {
      const fallback = $("provider-model").value.trim();
      const limits = fallback ? {context_window: $("provider-context").valueAsNumber, max_tokens: $("provider-tokens").valueAsNumber} : {};
      body = {...body, ...limits, base_url: $("provider-url").value.trim(), model_id: fallback,
        api_key: key, no_auth: noAuth, discover_models: discovery};
    }
    setStatus("providers-status", check ? "Checking the selected model…" : "Updating the custom provider…");
    const result = await api(check ? "/v1/providers/check" : "/v1/providers/custom", remove ? "DELETE" : "POST", body, 60000);
    if (request !== state.providerRead || !has("admin")) return;
    if (check) {
      if (!result.ok || result.model !== model) throw new Error("OMP did not confirm the selected model.");
      setStatus("providers-status", `OMP completed the check for ${result.model}.`);
    } else {
      if (remove) { form.reset(); renderProviderFormOptions(); }
      renderProviders(result);
      setStatus("providers-status", remove ? "Custom provider removed." : "Custom provider saved.");
    }
  } catch (error) {
    if (error.status === 401) throw error;
    if (request === state.providerRead) setStatus("providers-status", error.message);
  } finally {
    state.providerBusy = false;
    form.inert = false;
    if (request !== state.providerRead && state.view === "providers" && has("admin")) {
      await loadProviders();
    }
  }
}

function resetManagement() {
  state.managementRead++;
  state.resourceRead++;
  state.openedResource = null;
  $("management-root").replaceChildren();
  $("management-search").value = "";
  for (const id of ["management-config", "management-resource", "management-plugin"]) $(id).reset();
  state.availableSettings = {};
  state.managementRows = null;
  state.managementPage = 0;
  renderManagementInventory();
  renderConfigCatalog();
  setStatus("management-status");
}

async function loadManagement() {
  const selected = root();
  if (!selected) return;
  const request = ++state.managementRead;
  const path = `${rootPath()}/management`;
  $("management-root").textContent = [workspace()?.name, selected.environment, selected.path].join(" · ");
  setStatus("management-status", "Loading OMP inventory…");
  try {
    const data = await api(path, "GET", undefined, 180000);
    if (request !== state.managementRead) return;
    state.availableSettings = Object.fromEntries(Object.entries(data.settings?.effective || {})
      .filter(([, setting]) => setting && !setting.redacted));
    renderConfigCatalog();
    state.managementRows = managementInventory(data);
    renderManagementInventory();
    setStatus("management-status", (data.warnings || []).join("\n"));
  } catch (error) {
    if (request === state.managementRead && error.status !== 401) setStatus("management-status", error.message);
    else if (error.status === 401) throw error;
  }
}

function managementInventory({settings = {}, skills = {}, resources = [], mcp = [], plugins = {}}) {
  const rows = {settings: [], roles: [], resources: [], mcp: [], plugins: []};
  const scopeLabel = scope => ({project: "Project", user: "User"})[scope] || scope;
  const add = (category, name, detail, fields) => {
    if (name) rows[category].push({name, detail: detail.filter(Boolean).join(" · "), fields});
  };
  for (const [name, setting] of Object.entries(state.availableSettings)) {
    if (name === "modelRoles") continue;
    const scopes = ["project", "user"].filter(scope => Object.hasOwn(settings[scope] || {}, name));
    add("settings", name, [setting.type, setting.description, scopes.length && `Configured in ${scopes.map(scopeLabel).join(", ")}`],
      {form: "config", scope: scopes[0] || "project", kind: "setting", key: name});
  }
  const roles = scope => settings[scope]?.modelRoles?.value || {};
  const scopes = ["effective", "project", "user"];
  for (const name of new Set(scopes.flatMap(scope => Object.keys(roles(scope))))) {
    add("roles", name, scopes.filter(scope => Object.hasOwn(roles(scope), name)).map(scope =>
      `${scope === "effective" ? "Effective" : scopeLabel(scope)}: ${roles(scope)[name]}`),
    {form: "config", scope: Object.hasOwn(roles("user"), name) && !Object.hasOwn(roles("project"), name)
      ? "user" : "project", kind: "role", key: name});
  }
  const skillsByPath = new Map((skills.skills || []).map(skill => [skill.filePath, skill]));
  for (const row of resources) {
    const skill = row.kind === "skill" && skillsByPath.get(row.path);
    if (skill) skillsByPath.delete(row.path);
    add("resources", row.name, [row.kind.replaceAll("_", " "), scopeLabel(row.scope), skill && "Effective",
      !row.editable && "Read-only", row.path],
      row.editable && {form: "resource", scope: row.scope, kind: row.kind, name: row.name});
  }
  for (const skill of skillsByPath.values()) {
    add("resources", skill.name, ["Effective skill", skill.source, skill.filePath, skill.description]);
  }
  for (const source of mcp) {
    for (const server of source.servers || []) {
      add("mcp", server.name, [scopeLabel(source.scope), server.transport, server.enabled ? "Enabled" : "Disabled",
        !source.editable && "Read-only", source.path],
        source.editable && {form: "config", scope: source.scope, kind: "mcp", key: server.name});
    }
    for (const [field, kind, label] of [["disabled_servers", "mcp_disabled", "Denylist"], ["enabled_servers", "mcp_enabled", "Allowlist"]]) {
      for (const name of source[field] || []) add("mcp", name, [scopeLabel(source.scope), label, source.path],
        source.editable && source.scope === "user" && {form: "config", scope: "user", kind, key: name});
    }
  }
  for (const plugin of plugins.npm || []) {
    add("plugins", plugin.name, ["User", "npm", plugin.version, plugin.enabled ? "Enabled" : "Disabled"],
      {form: "plugin", scope: "user", action: plugin.enabled ? "disable" : "enable", target: plugin.name});
  }
  for (const plugin of plugins.marketplace || []) {
    const entry = plugin.entries?.[0];
    const enabled = entry?.enabled !== false;
    add("plugins", plugin.id, [scopeLabel(plugin.scope), "Marketplace", entry?.version, enabled ? "Enabled" : "Disabled",
      plugin.shadowedBy && `Overridden by ${scopeLabel(plugin.shadowedBy)}`],
    {form: "plugin", scope: plugin.scope, action: enabled ? "disable" : "enable", target: plugin.id});
  }
  return rows;
}

function renderManagementInventory() {
  const pageSize = 40;
  const category = $("management-category").value;
  const terms = $("management-search").value.toLowerCase().trim().split(/\s+/).filter(Boolean);
  const matches = (state.managementRows?.[category] || []).filter(({name, detail}) => {
    const text = `${name} ${detail}`.toLowerCase();
    return terms.every(term => text.includes(term));
  });
  state.managementPage = Math.max(0, Math.min(state.managementPage, Math.ceil(matches.length / pageSize) - 1));
  const start = state.managementPage * pageSize;
  const rows = matches.slice(start, start + pageSize).map(({name, detail, fields}) => {
    const item = elem("li");
    const metadata = elem("p", detail);
    metadata.className = "muted";
    item.append(elem("strong", name), metadata);
    if (fields) item.append(button(`${fields.form === "resource" ? "Open" : "Manage"} ${name}`, () => editInventoryRow(fields)));
    return item;
  });
  $("management-inventory").replaceChildren(...rows);
  setStatus("management-results", state.managementRows
    ? (matches.length ? `${start + 1}–${start + rows.length} of ${matches.length}` : "No matching entries.") : "");
  $("management-pages").hidden = matches.length <= pageSize;
  $("management-previous").disabled = start === 0;
  $("management-next").disabled = start + rows.length >= matches.length;
}

async function editInventoryRow({form, ...fields}) {
  if (state.managementBusy) return;
  const editor = $(`management-${form}`);
  editor.reset();
  for (const [field, value] of Object.entries(fields)) $(`${form}-${field}`).value = value;
  editor.closest("details").open = true;
  editor.scrollIntoView({block: "nearest"});
  $(`${form}-scope`).focus({preventScroll: true});
  if (form === "config") renderConfigCatalog();
  if (form === "resource") await openManagementResource();
}

function renderConfigCatalog() {
  const select = $("config-setting");
  const selected = select.value;
  const keys = Object.keys(state.availableSettings).sort();
  options(select, [["", "Select a setting"], ...keys.map((key) => [key, key])], selected, "");
  $("config-catalog").hidden = $("config-kind").value !== "setting" || !keys.length;
  setStatus("config-setting-description", state.availableSettings[select.value]?.description || "");
}

function resourceTarget() {
  return {
    scope: $("resource-scope").value,
    kind: $("resource-kind").value,
    name: $("resource-name").value.trim(),
  };
}

async function openManagementResource() {
  const target = resourceTarget();
  if (!target.name) throw new Error("Enter a resource name.");
  const request = ++state.resourceRead;
  const query = new URLSearchParams(target);
  const resource = await api(`${rootPath()}/management?${query}`, "GET", undefined, 180000);
  if (request !== state.resourceRead || String(new URLSearchParams(resourceTarget())) !== String(query)) return;
  state.openedResource = {query: String(query), revision: resource.revision};
  $("resource-content").value = resource.content;
}

async function writeManagement(route, body, verb, subject) {
  if (!has("admin") || state.managementBusy || !root()) return false;
  const target = root();
  const device = state.device;
  const epoch = state.adminEpoch;
  const expected = new URLSearchParams({root_path: target.path, root_environment: target.environment});
  const path = `${rootPath()}/management/${route}?${expected}`;
  if (!subject) throw new Error("Enter a name or target.");
  const executionRoot = [workspace()?.name, target.environment, target.path].join(" · ");
  const trust = route === "plugin" || route === "resource" || body.kind === "mcp"
    ? "\n\nOMP can load these resources as instructions or executable code. Continue only if you trust the source."
    : "";
  if (!window.confirm(`${verb} “${subject}” in the ${body.scope} OMP scope for ${executionRoot}?${trust}`)) return false;
  state.managementBusy = true;
  try {
    await api(path, "POST", {...body, confirmed: true}, 180000);
    if (state.device !== device || state.adminEpoch !== epoch || !has("admin") ||
        root()?.id !== target.id || root()?.path !== target.path) return false;
    await loadManagement();
    if ($("management-status").hidden) setStatus("management-status", "Change saved.");
    return true;
  } finally {
    state.managementBusy = false;
  }
}

function managementForm(id, work) {
  $(id).addEventListener("submit", (event) => {
    event.preventDefault();
    const control = event.submitter;
    if (!control || state.managementBusy) return;
    run(async () => {
      try {
        setStatus("management-status");
        await work(control.value);
      } catch (error) {
        if (error.status === 401) throw error;
        setStatus("management-status", error.message);
      }
    }, control);
  });
}

function resetRelease() {
  state.releaseRead++;
  $("engine-release-result").replaceChildren();
  $("engine-release-result").hidden = true;
}

async function checkEngineRelease() {
  const request = ++state.releaseRead;
  const target = root();
  const query = target?.environment?.startsWith("wsl:") ?
    "?" + new URLSearchParams({workspace_id: state.workspace, root_id: target.id}) : "";
  const status = $("engine-release-result");
  status.textContent = "Checking the upstream release…";
  status.hidden = false;
  try {
    const result = await api(`/v1/engine/releases${query}`, "GET", undefined, 30000);
    if (request !== state.releaseRead) return;
    if (result.engine && state.engineResult) {
      state.engineRead++;
      renderEngine({...state.engineResult, engine: result.engine});
    }
    const release = result.available;
    const version = (value) => value?.version || value || "Unavailable";
    const installed = version(result.installed);
    status.replaceChildren(elem("p", `${result.environment} · Installed ${installed} · Pinned ${version(result.pinned)}`),
      elem("p", release ? `Upstream ${release.version} · ${release.compatible ? "Compatible" : "Incompatible with this app"}` :
        result.release_error || "No upstream release information."));
    const published = new Date(release?.published_at);
    if (!Number.isNaN(published.valueOf())) status.append(elem("p", `Published ${published.toLocaleDateString()}`));
    if (release?.url && release.url.startsWith("https://")) {
      const link = elem("a", "Release notes");
      link.href = release.url;
      link.target = "_blank";
      link.rel = "noopener noreferrer";
      status.append(link);
    }
    if (result.probe_error) status.append(elem("p", result.probe_error));
    if (result.path) status.append(elem("p", `Selected executable · ${result.path}`));
    const external = result.external_installation;
    if (external) {
      if (external.launcher_path && external.launcher_path !== result.path && external.launcher_path !== external.resolved_path) {
        status.append(elem("p", `Launcher · ${external.launcher_path}`));
      }
      if (external.resolved_path && external.resolved_path !== result.path) {
        status.append(elem("p", `Resolved executable · ${external.resolved_path}`));
      }
      status.append(elem("p", `Installation owner · ${external.owner || "Unconfirmed"}`));
      if (external.manager_path) status.append(elem("p", `Manager executable · ${external.manager_path}`));
      if (external.remediation) status.append(elem("p", external.remediation));
    }
    if (result.bun_update) {
      status.append(button("Update through Bun…", () => changeEngine("bun-update", result.bun_update)));
    }
  } catch (error) {
    if (request === state.releaseRead && error.status !== 401) status.textContent = error.message;
    else if (error.status === 401) throw error;
  }
}

function engineTarget() {
  return root() ? {workspace_id: state.workspace, root_id: state.root} : {};
}

function engineTargetText() {
  const selected = root();
  return selected ? `${selected.environment || "windows"} · ${selected.path}` : "windows";
}

function renderTrustedControls() {
  const allowed = has("admin") && has("terminal");
  $("engine-path-form").hidden = !allowed;
  $("shutdown-panel").hidden = !allowed;
  const wsl = root()?.environment?.startsWith("wsl:");
  const path = $("engine-path");
  if (wsl) path.pattern = "/.+";
  else path.removeAttribute("pattern");
  $("engine-path-wsl-help").hidden = !wsl;
  path.placeholder = wsl ? "/usr/local/bin/omp" : "C:\\path\\to\\omp.exe";
}

function resetTrustedControls() {
  $("engine-path-form").reset();
  state.shutdownRead++;
  state.shutdownPreview = null;
  $("shutdown-panel").open = false;
  $("shutdown-confirm").hidden = true;
  $("shutdown-affected").replaceChildren();
  setStatus("shutdown-status");
}

function resetEngine() {
  state.engineRead++;
  state.engineChangeRead++;
  state.engineResult = null;
  state.engineChange = null;
  $("engine-details").textContent = "";
  setStatus("engine-change");
  $("engine-install").disabled = $("engine-rollback").disabled = true;
}

const engineChanging = () => state.engineBusy || state.engineChange?.state === "running";
const engineOperationLabel = (operation) =>
  ({install: "Install or repair", rollback: "Rollback", path: "Select executable", "bun-update": "Bun update"})[operation] || "OMP change";

async function refreshEngineChange() {
  if (!has("admin") || !supports("engine-change-status")) return false;
  const read = ++state.engineChangeRead;
  let change;
  try {
    ({change} = await api("/v1/engine/change", "GET", undefined, 8000));
  } catch (error) {
    if (error.status === 401) throw error;
    if (read === state.engineChangeRead && has("admin")) {
      setStatus("engine-change", "Engine change status unavailable. Reconnecting…");
    }
    return false;
  }
  if (read !== state.engineChangeRead || !has("admin")) return false;
  const previous = state.engineChange;
  state.engineChange = change;
  const activeEnvironment = root()?.environment || "windows";
  setStatus("engine-change", change && (change.state === "running" || change.environment === activeEnvironment) ?
    [engineOperationLabel(change.operation), change.environment, change.state, change.error].filter(Boolean).join(" · ") : "");
  if (state.engineResult) renderEngine(state.engineResult);
  return change && change.environment === activeEnvironment && change.state !== "running" &&
    (change.id !== previous?.id || change.state !== previous?.state);
}

function renderEngine(result) {
  state.engineResult = result;
  const engine = result.engine || {};
  const version = (release) => release?.version || (typeof release === "string" ? release : "");
  $("engine-details").textContent = [
    engine.error || [engine.version, engine.source].filter(Boolean).join(" · ") || "No engine selected",
    engine.path,
    version(result.pinned) && `Pinned release ${version(result.pinned)}`,
    result.release_probe_error,
    result.remediation,
  ].filter(Boolean).join(" · ");
  $("engine-install").disabled = !result.pinned || engineChanging();
  $("engine-rollback").disabled = !(result.rollback_available ?? Boolean(result.previous || result.rollback_to_existing)) ||
    engineChanging();
  $("engine-path-form").querySelector("button").disabled = engineChanging();
}

async function loadEngine() {
  if (!has("admin")) return;
  const request = ++state.engineRead;
  const params = String(new URLSearchParams(engineTarget()));
  $("engine-target").textContent = engineTargetText();
  if (!state.engineResult) $("engine-details").textContent = "Checking OMP in this environment…";
  try {
    const result = await api(`/v1/engine${params ? "?" + params : ""}`, "GET", undefined, 45000);
    if (request === state.engineRead && has("admin")) renderEngine(result);
  } catch (error) {
    if (error.status === 401) throw error;
    if (request === state.engineRead && has("admin")) {
      resetEngine();
      $("engine-details").textContent = error.message;
    }
  }
}

async function changeEngine(operation, bun) {
  const choose = operation === "path";
  if (!has("admin") || engineChanging() || choose && !has("terminal")) return;
  const path = choose ? $("engine-path").value.trim() : "";
  if (choose && !path) return;
  if (choose && root()?.environment?.startsWith("wsl:") && (!path.startsWith("/") || path === "/")) {
    throw new Error("Enter an absolute Linux path to the OMP executable.");
  }
  const verb = bun ? `Update the shared Bun installation from OMP ${bun.installed} to ${bun.target}` :
    choose ? `Use “${path}” for new OMP processes` :
    operation === "install" ? "Install or repair the pinned OMP release" : "Roll back the OMP engine";
  const details = bun ? `\n\n${bun.launcher}\nBun ${bun.manager_version} · ${bun.manager}\n${bun.packages_dir}\n${bun.registry}\n${(bun.packages || []).join("\n")}\n\nClose OMP in other clients before confirming.` : "";
  if (!window.confirm(`${verb} in ${engineTargetText()}?${details}`)) return;
  const target = engineTarget();
  const requestId = crypto.randomUUID();
  const epoch = state.adminEpoch;
  state.engineBusy = true;
  if (bun) resetRelease();
  if (state.engineResult) renderEngine(state.engineResult);
  let failure;
  try {
    await api(`/v1/engine/${operation}`, "POST", {...target, request_id: requestId, confirmed: true, ...(choose ? {path} : {}),
      ...(bun ? {confirmation:bun.confirmation} : {})}, 780000);
    const selected = engineTarget();
    if (choose && state.adminEpoch === epoch && selected.workspace_id === target.workspace_id && selected.root_id === target.root_id) {
      $("engine-path-form").reset();
    }
  } catch (error) {
    if (error.status === 401) throw error;
    failure = error;
  } finally {
    if (state.adminEpoch === epoch) {
      state.engineBusy = false;
      if (has("admin") && state.view === "engine") {
        await refreshEngineChange().catch(() => {});
        await loadEngine();
      }
    }
  }
  if (failure && state.engineChange?.id !== requestId) throw failure;
}

function renderShutdown(result, changed) {
  state.shutdownPreview = result;
  const sessions = result.affected || [];
  const terminals = result.terminals || [];
  const change = result.engine_change;
  const rows = [
    ...sessions.map((session) => `Session · ${session.name} · ${session.status}`),
    ...terminals.map((terminal) => `Terminal · ${terminalIdentity(terminal)}`),
  ];
  if (change) rows.push(`${engineOperationLabel(change.operation)} · ${change.environment} · Running`);
  $("shutdown-affected").replaceChildren(...rows.map((row) => elem("li", row)));
  setStatus("shutdown-status", change ? "Wait for the OMP change to finish, then preview shutdown again." :
    changed ? "Active work changed. Review this updated list and confirm again." :
    rows.length ? "These sessions and terminals will be stopped." : "No active sessions or terminals.");
  $("shutdown-confirm").hidden = Boolean(change);
}

async function shutdownHost(confirm) {
  if (!has("admin") || !has("terminal") || state.shutdownBusy) return;
  const preview = state.shutdownPreview;
  if (confirm && (!preview || preview.engine_change ||
      !window.confirm("Shut down the OMP GUI host? Start OMP GUI on the desktop to reconnect."))) return;
  const request = ++state.shutdownRead;
  state.shutdownBusy = true;
  try {
    const result = await api("/v1/shutdown", "POST", confirm ? {
      confirmed: true,
      sessions: (preview.affected || []).map(({id}) => id),
      terminals: (preview.terminals || []).map(({id}) => id),
    } : {});
    if (request !== state.shutdownRead || !has("admin") || !has("terminal")) return;
    if (result.stopping) showPair("Host stopped. Start OMP GUI on the desktop to reconnect.");
    else renderShutdown(result, confirm);
  } catch (error) {
    if (error.status === 401) throw error;
    if (request === state.shutdownRead) setStatus("shutdown-status", error.message);
  } finally {
    state.shutdownBusy = false;
  }
}

onForm("pair-form", async () => {
  const name = $("device-name").value.trim();
  const generation = ++state.pairPoll;
  try {
    const pairing = await api(pairPath, "POST", {name, ...(invitation ? {challenge: invitation} : {})});
    invitation = null;
    await watchPair(pairing, generation);
  } catch (error) {
    if (error.status === 410) invitation = null;
    throw error;
  }
});
$("sign-out").addEventListener("click", () => run(async () => {
  await api("/v1/remote/me", "DELETE");
  showPair();
}, $("sign-out")));
$("refresh").addEventListener("click", () => run(refresh, $("refresh")));
$("workspace").addEventListener("change", () => run(() =>
  selectRoot($("workspace").value, state.workspaces.find(({id}) => id === $("workspace").value)?.roots[0]?.id || "")));
$("root").addEventListener("change", () => run(() => selectRoot(state.workspace, $("root").value)));
$("open-registered-root").addEventListener("click", () => run(() => selectRoot(state.workspace, state.root)));
$("session-search").addEventListener("input", renderSessionList);
$("edit-workspace").querySelector("summary").addEventListener("click", () => {
  const current = workspace();
  if ($("edit-workspace").open || !current) return;
  state.workspaceEdit = current;
  $("edit-roots").replaceChildren();
  $("edit-project").value = current.project;
  $("edit-name").value = current.name;
  setStatus("workspace-edit-status");
  current.roots.forEach(addEditRoot);
  updateEditRoots();
});
$("add-root").addEventListener("click", () => addEditRoot().focus());
onForm("workspace-edit-form", saveWorkspace);
onForm("root-history-form", loadRootHistory);
onForm("workspace-form", async () => {
  const paths = $("workspace-paths").value.split(/\r?\n/).map((path) => path.trim()).filter(Boolean);
  const environment = $("workspace-environment").value || "windows";
  const roots = environment === "windows" ? {paths} : {roots: paths.map((path) => ({path, environment}))};
  const result = await api("/v1/workspaces", "POST", {
    project: $("project").value.trim(), name: $("workspace-name").value.trim(), ...roots,
  });
  $("workspace-form").reset();
  $("new-workspace").open = false;
  await refresh();
  await selectRoot(result.id, result.roots[0]?.id || "");
});
onForm("session-form", async () => {
  const resume = $("resume").value.trim();
  const model = $("session-model").value.trim();
  const result = await api("/v1/sessions", "POST", {
    workspace_id: state.workspace, root_id: state.root, name: $("session-name").value.trim(),
    ...(resume ? {resume} : {}), ...(model ? {model} : {}),
    context_root_ids: [...$("context-roots").selectedOptions].map(({value}) => value),
  });
  $("session-form").reset();
  $("new-session").open = false;
  await refresh();
  selectSession(result);
});
$("composer").addEventListener("submit", (event) => {
  event.preventDefault();
  run(submitPrompt);
});
$("message").addEventListener("input", () => {
  if (state.active) setDraftText(state.active, $("message").value);
});
$("draft-use-host").addEventListener("click", () => run(() => syncDraft(state.active, "load-host")));
$("draft-keep-local").addEventListener("click", () => run(() => syncDraft(state.active, "keep-local")));
$("send-mode").addEventListener("change", () => {
  if (state.active) state.active.draft.mode = $("send-mode").value;
});
for (const id of ["prompt-images", "prompt-camera"]) {
  $(id).addEventListener("change", () => run(() => addPromptImages($(id))));
}
$("take-photo").addEventListener("click", () => $("prompt-camera").click());
for (const [id, action, data] of [
  ["load-transcript", "get_messages_page", () => ({limit: 50})],
  ["load-entries", "get_entries"], ["load-tree", "get_tree"], ["fork-session", "fork"],
  ["navigate-tree", "navigate_tree", () => ({entryId: $("tree-entry").value})],
  ["fork-entry", "fork", () => ({entryId: $("tree-entry").value})],
]) {
  $(id).addEventListener("click", () => run(() => requestHistory(action, data?.())));
}
$("tree-entry").addEventListener("change", () => renderHistoryControls(state.active));
$("history-previous").addEventListener("click", () => run(() => changeHistoryPage(-1)));
$("history-next").addEventListener("click", () => run(() => changeHistoryPage(1)));
$("export-session").addEventListener("click", () => run(exportSession, $("export-session")));
$("subagent-panel").addEventListener("toggle", () => {
  if ($("subagent-panel").open) run(() => refreshSubagents());
});
$("subagent-refresh").addEventListener("click", () => run(() => refreshSubagents()));
$("subagent-picker").addEventListener("change", () => {
  const panel = state.active?.subagents;
  if (!panel) return;
  panel.transcript = null;
  panel.status = "";
  $("subagent-message").value = "";
  renderSubagents(panel);
});
$("subagent-load").addEventListener("click", () => run(loadSubagentMessages));
$("subagent-cancel").addEventListener("click", () => run(() => changeSubagent("cancel_subagent")));
$("subagent-steer").addEventListener("submit", (event) => {
  event.preventDefault();
  run(() => changeSubagent("steer_subagent"));
});
$("deliver-queue").addEventListener("click", () => run(() => queueAction("abort_and_deliver_queue")));
$("abort").addEventListener("click", () => run(() => sendAction("abort"), $("abort")));
$("detach").addEventListener("click", () => run(async () => {
  await detachSession(state.active);
  await refresh();
}, $("detach")));
$("attach-saved-session").addEventListener("click", () => run(() => sendAction("get_state"), $("attach-saved-session")));
$("open-saved-terminal").addEventListener("click", () => run(openSavedTerminal, $("open-saved-terminal")));
$("navigation-toggle").addEventListener("click", () => {
  const control = $("navigation-toggle");
  control.setAttribute("aria-expanded", String(control.getAttribute("aria-expanded") !== "true"));
});
for (const control of document.querySelectorAll("[data-action]")) {
  control.addEventListener("click", () => run(() => sendAction(control.dataset.action), control));
}
$("restore-conversation").addEventListener("click", () => {
  if (state.active && !state.active.recovering) {
    restoreConversation(state.active);
    renderSession(false);
  }
});
onForm("model-form", () => {
  const model = state.active.models[Number($("models").value)];
  return sendAction("set_model", {provider: model.provider, modelId: model.id});
});
onForm("thinking-form", () => sendAction("set_thinking_level", {level: $("thinking-level").value}));
onForm("rename-form", () => sendAction("set_session_name", {name: $("rename").value.trim()}));
$("mcp-check-form").addEventListener("submit", (event) => {
  event.preventDefault();
  if ($("mcp-check-submit").disabled) return;
  const check = run(() => sendAction("mcp_check", {server: $("mcp-check-server").value.trim()}));
  renderSession(false);
  void check.finally(() => renderSession(false));
});
$("mcp-reauth-copy").addEventListener("click", async () => {
  const active = state.active;
  if ($("mcp-reauth-copy").hidden || !active?.mcpReauthCommand) return;
  let message = "OAuth reauthorization command copied.";
  try {
    await navigator.clipboard.writeText(active.mcpReauthCommand);
  } catch {
    message = "Clipboard unavailable. Select and copy the command from the result.";
  }
  if (active === state.active) {
    active.actionStatus = message;
    renderSession(false);
  }
});
onForm("metadata-form", () => {
  const name = $("metadata-name").value.trim();
  if (!name) throw new Error("Enter a session name.");
  return updateMetadata({name});
});
$("pin-session").addEventListener("click", () => run(() => updateMetadata({pinned: !state.active?.pinned})));
$("archive-session").addEventListener("click", () => run(() => updateMetadata({archived: !state.active?.archived})));
$("create-worktree").addEventListener("click", () => run(createWorktree, $("create-worktree")));
$("refresh-worktrees").addEventListener("click", () => run(() => loadProject("worktrees"), $("refresh-worktrees")));
$("event-details").addEventListener("toggle", renderEventLog);
$("refresh-review").addEventListener("click", () => run(() => loadProject("review"), $("refresh-review")));
try {
  if (localStorage.getItem("omp-gui.diff-layout") === "split") $("review-layout").value = "split";
} catch {}
$("review-layout").addEventListener("change", () => {
  try { localStorage.setItem("omp-gui.diff-layout", $("review-layout").value); } catch {}
  renderFileReview();
});
onForm("file-search-form", searchFiles);
onForm("provider-form", () => changeProvider("save"));
$("provider-no-auth").addEventListener("change", renderProviderFormOptions);
$("provider-discover").addEventListener("change", renderProviderFormOptions);
$("provider-model").addEventListener("input", renderProviderFormOptions);
$("provider-remove").addEventListener("click", () => run(() => changeProvider("remove"), $("provider-remove")));
$("provider-login").addEventListener("click", () => run(openProviderLogin, $("provider-login")));
$("provider-account-id").addEventListener("input", () => {
  state.providerAccountsRead++;
  clearProviderAccounts();
  setStatus("provider-accounts-status");
  renderSelectedProviderLogin();
});
$("provider-account-selection").addEventListener("change", (event) => {
  $("provider-account-remove").disabled = !event.currentTarget.selectedOptions[0]?.dataset.revision;
});
$("provider-account-sign-in").addEventListener("click", () => {
  const provider = discoveredSignInProvider();
  if (provider) run(() => openProviderLogin(provider), $("provider-account-sign-in"));
});
for (const [id, action] of [["provider-accounts-discover", "providers"], ["provider-accounts-list", "list"], ["provider-account-remove", "remove"]]) {
  $(id).addEventListener("click", () => run(() => providerAccounts(action), action === "remove" ? null : $(id)));
}
$("provider-check").addEventListener("click", () => run(() => changeProvider("check"), $("provider-check")));
$("providers-refresh").addEventListener("click", () => run(loadProviders, $("providers-refresh")));
onForm("file-editor", openPreviewInEditor);
$("file-copy-path").addEventListener("click", copyFilePath);
$("file-reference").addEventListener("click", () => {
  const active = state.active;
  const control = $("file-reference");
  if (!has("files") || !has("session_actions") || !active || active.archived || control.hidden ||
      (active.environment || "windows") !== root()?.environment || !control.dataset.mention) return;
  const text = active.draft.text;
  setDraftText(active, text + (text && !/\s$/u.test(text) ? "\n" : "") + control.dataset.mention);
  state.view = "session";
  renderView();
  $("message").focus();
});
$("file-up").addEventListener("click", () => run(() => loadProject("files", state.fileStack.slice(0, -1))));
options($("resource-kind"), [
  "skill", "extension", "agent", "rule", "hook_pre", "hook_post", "template", "command",
  "instructions", "context", "sticky_rules", "system_prompt", "system_template",
].map((value) => [value, value.replaceAll("_", " ")]), "template", "");
options($("plugin-action"), [
  "install", "uninstall", "upgrade", "enable", "disable", "link",
  "marketplace_add", "marketplace_remove", "marketplace_update",
].map((value) => [value, value.replaceAll("_", " ")]), "", "");
$("config-kind").addEventListener("change", renderConfigCatalog);
$("config-setting").addEventListener("change", () => {
  const key = $("config-setting").value;
  const setting = state.availableSettings[key];
  if (!setting) return;
  $("config-key").value = key;
  $("config-value").value = setting.value === undefined ? "" : JSON.stringify(setting.value, null, 2);
  setStatus("config-setting-description", setting.description || "");
});
managementForm("management-config", async (operation) => {
  const kind = $("config-kind").value;
  const key = $("config-key").value.trim();
  let value = null;
  if (kind === "mcp_enabled" || kind === "mcp_disabled") {
    value = operation === "save";
  } else if (operation === "save") {
    try { value = JSON.parse($("config-value").value); }
    catch { throw new Error("Enter a valid JSON value."); }
    if (value === null) throw new Error("Use Remove override to clear the value.");
  }
  await writeManagement("config", {scope: $("config-scope").value, kind, key, value},
    operation === "save" ? "Save" : "Remove", key);
});
managementForm("management-resource", async (operation) => {
  if (operation === "open") return openManagementResource();
  const target = resourceTarget();
  const opened = state.openedResource;
  const revision = opened?.query === String(new URLSearchParams(target)) ? opened.revision : undefined;
  const remove = operation === "remove";
  if (remove && !revision) throw new Error("Open the resource before deleting it.");
  const content = remove ? null : $("resource-content").value;
  if (await writeManagement("resource", {...target, content, revision}, remove ? "Delete" : "Save", target.name)) {
    if (remove) {
      state.openedResource = null;
      $("resource-content").value = "";
    } else if (String(new URLSearchParams(resourceTarget())) === String(new URLSearchParams(target))) {
      await openManagementResource();
    }
  }
});
managementForm("management-plugin", async () => {
  const control = $("plugin-action");
  const target = $("plugin-target").value.trim();
  await writeManagement("plugin", {scope: $("plugin-scope").value, action: control.value, target},
    control.selectedOptions[0].textContent, target);
});
$("management-refresh").addEventListener("click", () => run(loadManagement, $("management-refresh")));
for (const [id, event] of [["management-category", "change"], ["management-search", "input"]]) {
  $(id).addEventListener(event, () => { state.managementPage = 0; renderManagementInventory(); });
}
for (const [id, offset] of [["management-previous", -1], ["management-next", 1]]) {
  $(id).addEventListener("click", () => { state.managementPage += offset; renderManagementInventory(); });
}
$("engine-release").addEventListener("click", () => run(checkEngineRelease, $("engine-release")));
$("engine-refresh").addEventListener("click", () => run(() => Promise.all([loadEngine(), refreshEngineChange()]), $("engine-refresh")));
onForm("engine-path-form", () => changeEngine("path"));
$("shutdown-preview").addEventListener("click", () => run(() => shutdownHost(false), $("shutdown-preview")));
$("shutdown-confirm").addEventListener("click", () => run(() => shutdownHost(true), $("shutdown-confirm")));
$("engine-install").addEventListener("click", () => run(() => changeEngine("install")));
$("engine-rollback").addEventListener("click", () => run(() => changeEngine("rollback")));
async function showView(view) {
  if (state.view === "providers") $("provider-key").value = "";
  state.view = view;
  state.projectRead++;
  renderView();
  saveNavigation();
  if (state.view === "engine") await Promise.all([loadEngine(), refreshEngineChange()]);
  else if (state.view === "management") await loadManagement();
  else if (state.view === "providers") await loadProviders();
  else if (state.view === "terminal") await terminalView?.load();
  else if (state.view !== "session") await loadProject(state.view);
}

for (const control of tabs) {
  control.addEventListener("click", () => run(() => showView(control.dataset.view)));
}

run(async () => {
  try {
    await openDevice(await api("/v1/remote/me"));
  } catch (error) {
    if (error.status !== 401) {
      showPair(error.message, true);
      return;
    }
    showPair();
    try {
      await watchPair(await api(pairPath), ++state.pairPoll);
    } catch (pairError) {
      if (pairError.status !== 404) throw pairError;
    }
  }
});
