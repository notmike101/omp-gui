"use strict";

const $ = (id) => document.getElementById(id);
const tabs = [...document.querySelectorAll("[data-view]")];
const state = {
  device: null, workspaces: [], sessions: [], active: null,
  workspace: "", root: "", view: "session", fileStack: [],
  projectRead: 0, pairPoll: 0, capabilities: null, engineBusy: false, reviewToken: null, environments: [],
  worktreeRequests: new Map(),
};
let terminalView;
let invitation = new URLSearchParams(location.hash.slice(1)).get("pair");
if (invitation !== null) history.replaceState(null, "", location.pathname + location.search);
const pairPath = "/v1/remote/pairing";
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
const encode = encodeURIComponent;
const workspace = () => state.workspaces.find(({id}) => id === state.workspace);
const root = () => workspace()?.roots.find(({id}) => id === state.root);
const sessionPath = (id) => `/v1/sessions/${encode(id)}`;
const rootPath = () => `/v1/workspaces/${encode(state.workspace)}/roots/${encode(state.root)}`;

class HttpError extends Error {
  constructor(status, message) {
    super(message);
    this.status = status;
  }
}

async function api(path, method = "GET", body) {
  const response = await fetch(path, {
    method, credentials: "same-origin", cache: "no-store", redirect: "error",
    headers: body === undefined ? {Accept: "application/json"} :
      {Accept: "application/json", "Content-Type": "application/json"},
    body: body === undefined ? undefined : JSON.stringify(body),
    signal: AbortSignal.timeout(15000),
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

function showPair(message = "") {
  state.device = state.active = null;
  state.capabilities = null;
  state.workspaces = [];
  state.sessions = [];
  state.environments = [];
  state.workspace = state.root = "";
  state.fileStack = [];
  state.reviewToken = null;
  state.worktreeRequests.clear();
  state.projectRead++;
  state.pairPoll++;
  terminalView?.reset();
  $("workbench").hidden = $("sign-out").hidden = true;
  for (const id of ["messages", "events", "extensions", "commands", "models", "sessions",
    "workspace", "root", "context-roots", "file-entries", "file-text", "file-path",
    "branch", "git-status", "diff", "staged", "engine-details", "worktree-list"]) $(id).replaceChildren();
  for (const id of ["session-form", "workspace-form", "composer", "rename-form", "model-form",
    "thinking-form", "review-form", "metadata-form"]) $(id).reset();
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
  window.setTimeout(() => checkDevice(device), 5000);
  $("pair").hidden = true;
  $("pair-code").textContent = $("pair-status").textContent = "";
  $("workbench").hidden = $("sign-out").hidden = false;
  $("connection").textContent = device.name;
  state.view = "session";
  renderNavigation();
  renderSession();
  if (!has("view")) {
    $("engine").textContent = "Workspace and session lists require View access.";
    renderNavigation();
    return;
  }
  const hello = await api("/v1/hello");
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
    await api("/v1/remote/me");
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
  const [workspaces, sessions] = await Promise.all([
    supports("workspaces") ? api("/v1/workspaces") : [],
    supports("sessions") ? api("/v1/sessions") : [],
  ]);
  if (state.device !== device) return;
  state.workspaces = workspaces;
  state.sessions = sessions;
  if (state.root && !root()) {
    const next = workspace() || workspaces[0];
    return selectRoot(next?.id || "", next?.roots[0]?.id || "");
  }
  if (!workspace()) state.workspace = workspaces[0]?.id || "";
  if (!root()) state.root = workspace()?.roots[0]?.id || "";
  const current = sessions.find(({id}) => id === state.active?.id);
  if (current) applyMetadata(current);
  renderNavigation();
  if (state.view !== "session") await loadProject(state.view, state.fileStack);
}

function renderNavigation() {
  options($("workspace"), state.workspaces.map((row) => [row.id, row.name]), state.workspace, "No workspaces");
  const roots = workspace()?.roots || [];
  options($("root"), roots.map((row) =>
    [row.id, row.environment && row.environment !== "windows" ? `${row.path} · ${row.environment}` : row.path]),
  state.root, "No roots");
  options($("context-roots"), roots.filter((row) => row.id !== state.root)
    .map((row) => [row.id, row.path]), "", "");
  $("new-workspace").hidden = !(has("create_workspaces") && supports("workspaces"));
  $("new-session").hidden = !(root() && has("create_sessions") && supports("sessions"));
  const source = root();
  $("create-worktree").hidden = !(has("review_write") && source &&
    (!source.environment || source.environment === "windows"));
  $("refresh").hidden = !has("view");
  renderSessionList();
  renderView();
  renderEnvironment();
  terminalView?.render();
}

function renderEnvironment() {
  const field = $("workspace-environment");
  $("workspace-environment-field").hidden = !state.environments.length;
  options(field, [["windows", "Windows"], ...state.environments.map((distro) =>
    [`wsl:${distro.name}`, `WSL · ${distro.name}`])], field.value, "");
}

function renderSessionList() {
  const available = state.sessions.filter((session) =>
    session.workspace_id === state.workspace && session.root_id === state.root);
  $("sessions").replaceChildren(...available.map((session) => {
    const entry = button(session.name, () => selectSession(session));
    entry.setAttribute("aria-pressed", String(state.active?.id === session.id));
    const status = [session.pinned && "Pinned", session.archived ? "Archived" : session.status];
    entry.append(elem("span", ` · ${status.filter(Boolean).join(" · ")}`));
    entry.lastChild.className = "muted";
    return entry;
  }));
  if (!available.length && has("view")) $("sessions").append(elem("p", "No sessions in this root."));
}

function renderView() {
  const available = {
    session: true,
    review: Boolean(root() && has("review") && supports("review")),
    worktrees: Boolean(workspace() && has("review")),
    files: Boolean(root() && has("files") && supports("files")),
    engine: has("admin"),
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

function selectRoot(workspaceId, rootId) {
  if (workspaceId !== state.workspace) $("worktree-list").replaceChildren();
  state.workspace = workspaceId;
  state.root = rootId;
  state.fileStack = [];
  state.reviewToken = null;
  $("review-form").hidden = true;
  $("review-form").reset();
  state.projectRead++;
  state.active = null;
  renderNavigation();
  renderSession();
  if (["review", "files", "worktrees"].includes(state.view)) return loadProject(state.view);
}

function selectSession(session) {
  state.view = "session";
  renderView();
  if (state.active?.id === session.id) return;
  const active = {
    ...session, cursor: 0, epoch: null, messages: [], live: new Map(), dialogs: new Map(),
    events: [], pendingActions: new Map(), attached: undefined, gap: false, actionStatus: "",
    models: [], commands: [], initialState: true, recovering: false,
  };
  state.active = active;
  $("composer").reset();
  $("rename").value = session.name;
  $("metadata-name").value = session.name;
  $("session-metadata").open = false;
  $("commands").replaceChildren();
  $("model-form").hidden = true;
  $("messages").replaceChildren();
  $("extensions").replaceChildren();
  renderSessionList();
  renderSession();
  poll(active);
}

async function poll(active) {
  if (state.active !== active) return;
  try {
    const query = new URLSearchParams({after: active.cursor});
    if (active.epoch) query.set("epoch", active.epoch);
    const page = await api(`${sessionPath(active.id)}/events?${query}`);
    if (state.active !== active) return;
    const epochChanged = active.epoch && page.epoch && active.epoch !== page.epoch;
    if (epochChanged || page.cursor < active.cursor) {
      active.cursor = 0;
      active.events = [];
      active.messages = [];
      active.live.clear();
      active.dialogs.clear();
      active.pendingActions.clear();
      active.recovering = false;
      $("extensions").replaceChildren();
    }
    active.epoch = page.epoch || null;
    active.status = page.status;
    active.attached = page.attached;
    active.gap = active.gap || page.gap;
    if (page.gap) active.live.clear();
    let changed = Boolean(epochChanged || page.gap);
    for (const row of page.events) {
      if (row.seq > active.cursor) {
        applyEvent(active, row.event);
        active.events.push(row);
        changed = true;
      }
    }
    active.cursor = page.cursor;
    active.events.splice(0, Math.max(0, active.events.length - 60));
    if (Array.isArray(page.pending)) {
      const pending = new Set(page.pending.map(({id}) => id));
      for (const id of active.dialogs.keys()) if (!pending.has(id)) active.dialogs.delete(id);
      for (const item of page.pending) noteDialog(active, item);
    }
    renderSession(changed);
    if (!active.archived && !active.metadataBusy && has("session_actions") && active.initialState) {
      active.initialState = false;
      await sendAction("get_state", {}, active);
    }
    if (!active.archived && !active.metadataBusy && has("session_actions") && page.gap && !active.recovering) {
      active.recovering = true;
      await sendAction("get_messages", {}, active).catch((error) => {
        active.recovering = false;
        throw error;
      });
    }
    if (state.active === active) $("connection").textContent = state.device.name;
  } catch (error) {
    if (state.active !== active) return;
    if (error.status === 401) showPair("This device’s access expired or was revoked.");
    else {
      $("connection").textContent = error.status ? error.message : "Connection interrupted";
      if (error.status && error.status !== 403) {
        active.actionStatus = error.message;
        renderSession(false);
      }
    }
  }
  if (state.active === active) window.setTimeout(() => poll(active), document.hidden ? 5000 : 1000);
}

function contentBlocks(content) {
  if (typeof content === "string") return new Map([[0, content]]);
  return new Map((Array.isArray(content) ? content : []).flatMap((block, index) => {
    if (block.type === "text") return [[index, block.text]];
    if (block.type === "toolCall") return [[index, `Tool: ${block.name}`]];
    if (block.type === "image") return [[index, "[Image]"]];
    return [];
  }));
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
  if (typeof message.content === "string" || message.content?.length) {
    row.blocks = contentBlocks(message.content);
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
      $("message").value = event.text || "";
    } else noteDialog(active, event);
  } else if (event.type === "host_dialog_resolved") {
    active.dialogs.delete(event.id);
    active.actionStatus = "Extension response delivered.";
  } else if (event.type === "prompt_result") {
    active.actionStatus = event.status === "error" ? event.error?.message || "Prompt failed." :
      event.status === "aborted" ? "Prompt stopped." : "Prompt completed.";
  } else if (event.type === "extension_error") {
    active.actionStatus = event.error || "Extension failed";
  } else if (event.type === "model_changed") {
    active.model = event.model || active.model;
  } else if (event.type === "response") {
    handleResponse(active, event);
  }
}

function handleResponse(active, event) {
  const request = active.pendingActions.get(event.id);
  active.pendingActions.delete(event.id);
  if (event.command === "get_messages") active.recovering = false;
  if (event.success === false) {
    active.actionStatus = `${event.command}: ${event.error}`;
    return;
  }
  const data = event.data;
  if (event.command === "get_messages") {
    const messages = data?.messages || data;
    if (Array.isArray(messages)) {
      const incoming = messages.map((message) => ({role: message.role, blocks: contentBlocks(message.content)}));
      for (const [key, row] of active.live) {
        const match = incoming.findLast((message) => message.role === row.role &&
          blockText(message).startsWith(blockText(row)));
        if (match) active.live.set(key, match);
        else incoming.push(row);
      }
      active.messages = incoming;
      active.gap = false;
    }
  } else if (event.command === "get_available_models") {
    active.models = (data?.models || data || []).filter((model) => model.id && model.provider);
    options($("models"), active.models.map((model, index) =>
      [String(index), `${model.name || model.id} · ${model.provider}`]), "");
    $("model-form").hidden = !active.models.length;
  } else if (["get_commands", "get_available_commands"].includes(event.command)) {
    active.commands = data?.commands || data || [];
    $("commands").replaceChildren(...active.commands.map((command) =>
      button(`/${command.name}${command.description ? ` · ${command.description}` : ""}`, () => {
        $("message").value = `/${command.name} `;
        $("message").focus();
      })));
  } else if (event.command === "get_state") {
    active.model = data?.model;
    if (data?.thinkingLevel) setThinking(data.thinkingLevel);
  } else if (event.command === "set_model") {
    active.model = data?.model || data || request?.data.modelId;
  } else if (event.command === "set_thinking_level") {
    if (request) setThinking(request.data.level);
  } else if (event.command === "set_session_name" && request) {
    if ($("metadata-name").value === active.name) $("metadata-name").value = request.data.name;
    active.name = request.data.name;
    const row = state.sessions.find(({id}) => id === active.id);
    if (row) row.name = active.name;
    renderSessionList();
  }
  if (request && event.command !== "prompt") active.actionStatus = `${event.command.replaceAll("_", " ")} completed.`;
}

function setThinking(level) {
  const control = $("thinking-level");
  if (![...control.options].some((entry) => entry.value === level)) control.add(new Option(level, level));
  control.value = level;
}

const blockText = (row) => [...row.blocks].sort(([a], [b]) => a - b).map(([, value]) => value).filter(Boolean).join("\n\n");

function renderSession(changed = true) {
  const active = state.active;
  $("session-title").textContent = active?.name || "Choose a session";
  $("session-status").textContent = active?.archived ? "Archived" : active?.status || "";
  const model = active?.model?.name || active?.model?.id || (typeof active?.model === "string" ? active.model : "");
  $("session-meta").textContent = [model, active?.cwd].filter(Boolean).join(" · ");
  const writable = Boolean(active && has("session_actions"));
  $("session-controls").hidden = !writable || active.archived;
  $("session-metadata").hidden = !writable;
  $("pin-session").textContent = active?.pinned ? "Unpin" : "Pin";
  $("archive-session").textContent = active?.archived ? "Restore" : "Archive";
  $("archive-session").hidden = !active?.archived && !supports("detach");
  for (const id of ["save-session-name", "pin-session", "archive-session"]) {
    $(id).disabled = Boolean(active?.metadataBusy);
  }
  $("event-gap").hidden = !active?.gap;
  $("event-details").hidden = !active;
  $("abort").disabled = active?.attached === false;
  $("detach").hidden = !(active?.attached && supports("detach"));
  const actionStatus = active?.actionStatus || "";
  $("action-status").hidden = !actionStatus;
  $("action-status").textContent = actionStatus;
  if (changed) {
    const list = $("messages");
    const stick = list.scrollHeight - list.scrollTop - list.clientHeight < 36;
    const rows = (active?.messages || []).slice(-150).flatMap((row) => {
      const content = blockText(row);
      if (!content) return [];
      const article = elem("article");
      article.className = row.role === "user" ? "message user" : "message";
      article.append(elem("strong", row.role === "assistant" ? "OMP" : row.role || "Message"), elem("p", content));
      return [article];
    });
    list.replaceChildren(...rows);
    if (stick) list.scrollTop = list.scrollHeight;
    renderEventLog();
  }
  renderDialogs(active);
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
  const inputTypes = ["text", "password", "email", "number", "checkbox", "radio", "hidden", "search", "tel", "url", "date", "time"];
  for (const original of source.content.querySelectorAll("input[name], textarea[name], select[name]")) {
    if (original.disabled || (original.tagName === "INPUT" && !inputTypes.includes(original.type))) continue;
    const input = elem(original.tagName.toLowerCase());
    input.name = original.name;
    input.required = original.required;
    if (input.tagName === "INPUT") {
      input.type = original.type;
      input.checked = original.checked;
    }
    if (input.tagName === "SELECT") {
      input.multiple = original.multiple;
      for (const option of original.options) {
        const native = new Option(option.text, option.value, option.defaultSelected, option.selected);
        native.disabled = option.disabled;
        input.add(native);
      }
    } else {
      input.value = original.value;
      input.placeholder = original.placeholder;
    }
    const label = elem("label", original.getAttribute("aria-label") || original.labels?.[0]?.textContent.trim() || original.name);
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

async function sendAction(action, data = {}, active = state.active) {
  if (!active || active.archived || state.active !== active) return;
  const id = crypto.randomUUID();
  active.pendingActions.set(id, {action, data});
  if (active.pendingActions.size > 120) active.pendingActions.delete(active.pendingActions.keys().next().value);
  try {
    const reply = await api(`${sessionPath(active.id)}/actions`, "POST", {id, action, data});
    if (!reply.accepted) throw new Error("The host did not accept the action.");
    if (state.active === active && active.pendingActions.has(id)) {
      active.actionStatus = "Accepted. Waiting for OMP.";
      renderSession(false);
    }
  } catch (error) {
    active.pendingActions.delete(id);
    throw error;
  }
}

function applyMetadata(row) {
  const active = state.active;
  if (active?.id !== row.id) return;
  if ($("metadata-name").value === active.name) $("metadata-name").value = row.name;
  if ($("rename").value === active.name) $("rename").value = row.name;
  if (row.archived) {
    active.attached = false;
    active.initialState = true;
  }
  Object.assign(active, {name: row.name, pinned: row.pinned, archived: row.archived});
  renderSession(false);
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
  if (state.active === active) renderSession(false);
}

async function createWorktree() {
  const source = root();
  if (!source || (source.environment && source.environment !== "windows") || !has("review_write")) return;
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
  const {path: location, branch, merge_ref: mergeRef} = preview.worktree;
  if (!window.confirm(`Remove this worktree?\n${location}\n${branch} · ${mergeRef}`)) return;
  const result = await api(path, "POST", {confirmation: preview.confirmation});
  if (result.removed !== true) throw new Error("The host did not confirm removal.");
  if (state.device === device) await refresh();
}

async function loadProject(view, stack = state.fileStack) {
  if (view === "worktrees") {
    const request = ++state.projectRead;
    const rows = await api("/v1/worktrees");
    if (request !== state.projectRead) return;
    const entries = rows.filter((row) => row.workspace_id === state.workspace).map((row) => {
      const item = elem("li");
      item.append(button(row.path, () => selectRoot(row.workspace_id, row.root_id)));
      const details = elem("p", `${row.branch} · ${row.merge_ref}`);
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
    const result = await api(`${rootPath()}/review`);
    if (request !== state.projectRead) return;
    renderReview(result);
  } else if (view === "files") {
    const path = stack.at(-1) || "";
    const result = await api(`${rootPath()}/files?${new URLSearchParams({path})}`);
    if (request !== state.projectRead) return;
    state.fileStack = stack;
    $("file-up").disabled = !stack.length;
    $("file-path").textContent = result.path || path || root().path;
    $("file-text").hidden = typeof result.text !== "string";
    $("file-text").textContent = result.text || "";
    $("file-entries").replaceChildren(...(result.entries || []).map((entry) => {
      const row = elem("li");
      row.append(button(entry.directory ? `${entry.name}/` : entry.name,
        () => loadProject("files", [...state.fileStack, entry.path])));
      return row;
    }));
  }
}

function renderReview(result) {
  $("branch").textContent = result.branch || result.error || "Detached HEAD";
  $("git-status").textContent = result.status || "Working tree clean";
  $("diff").textContent = result.diff || "No unstaged diff";
  $("staged").textContent = result.staged || "No staged diff";
  state.reviewToken = result.token || null;
  $("review-form").hidden = !(state.reviewToken && has("review_write"));
}

async function loadEngine() {
  const device = state.device;
  const result = await api("/v1/engine");
  if (state.device !== device) return;
  const engine = result.engine || {};
  const version = (release) => release?.version || (typeof release === "string" ? release : "");
  $("engine-details").textContent = [
    engine.error || [engine.version, engine.source].filter(Boolean).join(" · ") || "No engine selected",
    engine.path,
    version(result.pinned) && `Pinned release ${version(result.pinned)}`,
    version(result.latest) && `Latest release ${version(result.latest)}`,
  ].filter(Boolean).join(" — ");
  $("engine-install").disabled = !result.pinned;
  $("engine-rollback").disabled = !(result.previous || result.rollback_to_existing);
}

async function changeEngine(operation) {
  if (state.engineBusy || !window.confirm(`${operation === "install" ? "Install the pinned OMP release" : "Roll back the OMP engine"} on the host?`)) return;
  state.engineBusy = true;
  const installWasDisabled = $("engine-install").disabled;
  const rollbackWasDisabled = $("engine-rollback").disabled;
  $("engine-install").disabled = $("engine-rollback").disabled = true;
  try {
    await api(`/v1/engine/${operation}`, "POST", {confirmed: true});
    await loadEngine();
  } catch (error) {
    $("engine-install").disabled = installWasDisabled;
    $("engine-rollback").disabled = rollbackWasDisabled;
    throw error;
  } finally {
    state.engineBusy = false;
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
onForm("composer", async () => {
  const field = $("message");
  const text = field.value;
  if (!text.trim()) throw new Error("Enter a message.");
  const active = state.active;
  await sendAction($("send-mode").value, {message: text}, active);
  if (state.active === active && field.value === text) field.value = "";
});
$("abort").addEventListener("click", () => run(() => sendAction("abort"), $("abort")));
$("detach").addEventListener("click", () => run(() => detachSession(state.active), $("detach")));
for (const control of document.querySelectorAll("[data-action]")) {
  control.addEventListener("click", () => run(() => sendAction(control.dataset.action), control));
}
onForm("model-form", () => {
  const model = state.active.models[Number($("models").value)];
  return sendAction("set_model", {provider: model.provider, modelId: model.id});
});
onForm("thinking-form", () => sendAction("set_thinking_level", {level: $("thinking-level").value}));
onForm("rename-form", () => sendAction("set_session_name", {name: $("rename").value.trim()}));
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
$("review-form").addEventListener("submit", (event) => {
  event.preventDefault();
  if (!event.submitter || !state.reviewToken) return;
  const controls = [...$("review-form").querySelectorAll("button")];
  if (controls.some((control) => control.disabled)) return;
  const request = ++state.projectRead;
  const path = $("review-path").value;
  const body = {id: crypto.randomUUID(), kind: event.submitter.value, path, token: state.reviewToken};
  controls.forEach((control) => control.disabled = true);
  run(async () => {
    try {
      const review = await api(`${rootPath()}/review`, "POST", body);
      if (request === state.projectRead) renderReview(review);
    } finally {
      controls.forEach((control) => control.disabled = false);
    }
  });
});
$("file-up").addEventListener("click", () => run(() => loadProject("files", state.fileStack.slice(0, -1))));
$("engine-refresh").addEventListener("click", () => run(loadEngine, $("engine-refresh")));
$("engine-install").addEventListener("click", () => run(() => changeEngine("install")));
$("engine-rollback").addEventListener("click", () => run(() => changeEngine("rollback")));
for (const control of tabs) {
  control.addEventListener("click", () => run(async () => {
    state.view = control.dataset.view;
    state.projectRead++;
    renderView();
    if (state.view === "engine") await loadEngine();
    else if (state.view === "terminal") await terminalView?.load();
    else if (state.view !== "session") await loadProject(state.view);
  }));
}

run(async () => {
  try {
    await openDevice(await api("/v1/remote/me"));
  } catch (error) {
    if (error.status !== 401) {
      showPair(error.message);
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
