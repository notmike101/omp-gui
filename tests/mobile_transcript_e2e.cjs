const assert = require("node:assert/strict");
const fs = require("node:fs/promises");
const http = require("node:http");
const path = require("node:path");
const {chromium} = require("playwright");

const files = new Map([
  ["/", ["index.html", "text/html"]], ["/app.js", ["app.js", "text/javascript"]],
  ["/app.css", ["app.css", "text/css"]], ["/terminal.js", ["terminal.js", "text/javascript"]],
  ["/vendor/markdown-it.js", ["vendor/markdown-it.js", "text/javascript"]],
]);
const root = {id: "r", path: "D:/synthetic", environment: "windows"};
const linuxRoot = {id: "linux", path: "/mnt/d/Fixture roots/作業", environment: "wsl:Fixture"};
const previewPath = "File with spaces 文.txt";
const session = {id: "s", workspace_id: "w", root_id: "r", name: "Synthetic transcript",
  cwd: root.path, environment: root.environment, status: "idle"};
const events = [];
const messages = Array.from({length: 3000}, (_, index) => ({
  role: index % 2 === 0 ? "user" : "assistant",
  content: `Synthetic row #${index} with selectable output`,
}));
const historyRequests = [];
let branchMessages = messages;
let revoked = false;
let viewing = false;
let managing = false;
let detached = false;
let removedRoot = false;
let relocatedRoot = false;
let savedAvailable = true;
let draftText = "";
let engineStateRequests = 0;
let deviceId = "fixture-device";
let pending = [];
let bunUpdated = false;
let bunStarted = false;
let bunRequest;
let providerRemoval;
let providerLogin;
let customSave;

function emit(event) {
  events.push({seq: events.length + 1, event});
}

const server = http.createServer(async (request, response) => {
  const url = new URL(request.url, "http://localhost");
  const route = url.pathname;
  const reply = (body, status = 200) => {
    response.writeHead(status, {"Content-Type": "application/json"});
    response.end(JSON.stringify(body));
  };
  if (files.has(route)) {
    const [name, mime] = files.get(route);
    let content = await fs.readFile(path.join(__dirname, "..", "mobile", name));
    if (name === "vendor/markdown-it.js") {
      const notices = await fs.readFile(path.join(__dirname, "..", "mobile", "vendor", "markdown-it.LICENSE"));
      content = Buffer.concat([Buffer.from("/*\n"), notices, Buffer.from("\n*/\n"), content]);
    }
    response.writeHead(200, {"Content-Type": mime});
    return response.end(content);
  }
  if (route === "/v1/remote/me") return reply({id: deviceId, name: "Fixture", scopes: viewing ? ["view"] :
    ["view", "session_actions", "files", ...(managing ? ["admin", "terminal"] : [])]});
  if (route === "/v1/hello") return reply({version: 1, capabilities: ["workspaces", "sessions", "view-history", "saved-history", "files", "management", "engine-change-status", "mcp-check", "providers", "provider-accounts", "provider-login", "provider-login-target", "provider-discovery", "provider-discovery-only"]});
  if (route === "/v1/terminals/provider-login") {
    let body = "";
    for await (const chunk of request) body += chunk;
    providerLogin = JSON.parse(body);
    return reply({error: "Synthetic provider unavailable"}, 400);
  }
  if (route === "/v1/providers") return reply({models: [], agent_dir: "/fixture/omp", custom_provider_id: "omp-gui-custom"});
  if (route === "/v1/providers/custom") {
    let body = "";
    for await (const chunk of request) body += chunk;
    customSave = JSON.parse(body);
    return reply({agent_dir: "/fixture/omp", custom_provider_id: "omp-gui-custom",
      models: [{provider: "omp-gui-custom", id: "discovered", selector: "omp-gui-custom/discovered"}],
      custom: {model_id: customSave.model_id, context_window: customSave.context_window ?? null,
        max_tokens: customSave.max_tokens ?? null, discover_models: true, no_auth: true}});
  }
  if (route === "/v1/providers/accounts") {
    let body = "";
    for await (const chunk of request) body += chunk;
    const action = JSON.parse(body);
    if (action.action === "providers") return reply({providers: [{id: "fixture-oauth", name: "Fixture provider", available: true}]});
    if (action.action === "list") return reply({accounts: [{credentialId: 23, label: "Synthetic account", type: "oauth", revision: "a".repeat(64)}]});
    providerRemoval = action;
    return reply({removed: true, still_authenticated: true, disconnect_failed: false});
  }
  if (route === "/v1/workspaces") return reply([{id: "w", project: "Synthetic", name: "Root", roots: removedRoot ? [linuxRoot] :
    [relocatedRoot ? {...root, path: "D:/replacement"} : root, linuxRoot]}]);
  if (route === "/v1/engine" || route === "/v1/engine/releases") {
    assert(managing && !viewing && url.searchParams.get("root_id") === linuxRoot.id);
    const installed = bunUpdated ? "19.3.0" : "19.2.0";
    if (route === "/v1/engine") return reply({engine: {version: installed, path: "omp"}, pinned: "19.3.0"});
    return reply({installed, pinned: "19.3.0", environment: linuxRoot.environment, bun_update: {
      confirmation: "fixture-confirmation", installed, target: "19.3.0", manager_version: "1.4.4",
      launcher: "/usr/local/bin/omp", manager: "/home/fixture/bin/bun", packages_dir: "/home/fixture/global/node_modules",
      registry: "https://registry.npmjs.org/", packages: ["@oh-my-pi/pi-natives-linux-x64@19.3.0"],
    }});
  }
  if (route === "/v1/engine/change") {
    assert(managing && !viewing);
    return reply({change: bunStarted ? {id: bunRequest, environment: linuxRoot.environment,
      operation: "bun-update", state: bunUpdated ? "completed" : "running", error: null} : null});
  }
  if (route === "/v1/shutdown") {
    assert(managing && !viewing && request.method === "POST");
    const chunks = [];
    for await (const chunk of request) chunks.push(chunk);
    assert.deepEqual(JSON.parse(Buffer.concat(chunks)), {});
    return reply({stopping: false, affected: [], terminals: [], engine_change: bunStarted && !bunUpdated ?
      {id: bunRequest, environment: linuxRoot.environment, operation: "bun-update", state: "running"} : null});
  }
  if (route === "/v1/engine/bun-update") {
    assert(managing && !viewing);
    const chunks = [];
    for await (const chunk of request) chunks.push(chunk);
    const {request_id: id, ...body} = JSON.parse(Buffer.concat(chunks));
    assert.deepEqual(body, {workspace_id: "w", root_id: linuxRoot.id,
      confirmed: true, confirmation: "fixture-confirmation"});
    assert.match(id, /^[0-9a-f-]{36}$/);
    if (bunStarted) {
      assert.equal(id, bunRequest, "A transport retry must preserve the request ID");
      return reply({error: "The host is finishing this request."}, 409);
    }
    bunRequest = id;
    bunStarted = true;
    return response.destroy();
  }
  if (route === "/v1/workspaces/w/roots/linux/management") {
    assert(!viewing);
    return reply({
      settings: {effective: {"safe.option": {description: "Searchable description", type: "string", value: "value-marker"},
        "auth.secret": {description: "Credential", redacted: true, value: "secret-marker"},
        ...Object.fromEntries(Array.from({length: 42}, (_, i) => [`fixture.option-${i}`, {type: "string"}]))},
        project: {"safe.option": {value: "configured-marker"}}},
      skills: {skills: [{name: "external-skill", source: "discovered", filePath: "/remote/skill/SKILL.md"}]},
      resources: [{kind: "template", scope: "project", name: "review.md", path: "/project/.omp/prompts/review.md", editable: true}],
      mcp: [{scope: "user", path: "/home/fixture/mcp.json", editable: false,
        servers: [{name: "external-mcp", transport: "stdio", enabled: false}]}],
      plugins: {marketplace: [{id: "demo@fixture", scope: "project", entries: [{version: "1.2.3"}]}]},
    });
  }
  if (route === "/v1/workspaces/w/roots/r/files" || route === "/v1/workspaces/w/roots/linux/files") {
    assert(!viewing, "View alone must not browse files");
    const requested = url.searchParams.get("path");
    if (!requested) return reply({entries: [{path: previewPath, name: previewPath, directory: false}]});
    assert.equal(requested, previewPath);
    return reply({path: previewPath, text: "Synthetic file",
      omp_mention: `@"${route.includes("/linux/") ? linuxRoot.path : root.path}/${previewPath}"`});
  }
  if (route === "/v1/sessions") return reply([detached ? {...session, root_registered: !removedRoot,
    execution_block: relocatedRoot ? "root_relocated" : null,
    omp_file: savedAvailable ? "D:/synthetic/saved.jsonl" : null, status: "detached"} : session]);
  if (route === "/v1/sessions/s/draft") return reply({revision: 0, text: draftText});
  if (route === "/v1/sessions/s/actions" || route === "/v1/sessions/s/history-page") {
    assert(!removedRoot && !relocatedRoot, "unavailable roots must not submit actions to OMP");
    const chunks = [];
    for await (const chunk of request) chunks.push(chunk);
    const input = JSON.parse(Buffer.concat(chunks));
    const viewPage = route.endsWith("/history-page");
    assert.equal(viewPage, viewing, "View devices may only use the read-only history route");
    const {id, action, data} = viewPage ?
      {id: `view-history:${input.id}`, action: "get_messages_page", data: input} : input;
    if (viewPage) assert.equal(input.action, undefined);
    if (action === "get_state") engineStateRequests++;
    assert.notEqual(action, "get_messages", "client must not request an unbounded snapshot");
    if (action === "mcp_check") {
      const result = data.server === "fixture:auth" ? {
        status: "authentication_failed", message: "Authentication failed (HTTP 401).",
        reauth_command: "/mcp reauth fixture:auth",
      } : {status: "not_found", message: "OMP did not find the server."};
      emit({type: "response", id, command: action, success: true, data: result});
    }
    if (action === "get_messages_page") {
      assert(!detached, "detached transcript must use the non-attaching saved-history route");
      historyRequests.push(data);
      if (data.cursor === "stale-fixture-cursor") {
        emit({type: "response", id, command: action, success: false, code: "stale_cursor"});
      } else {
        const offset = Number(data.cursor || 0);
        const next = offset + data.limit;
        emit({type: "response", id, command: action, success: true, data: {
          messages: branchMessages.slice(offset, next), totalMessages: branchMessages.length,
          ...(next < branchMessages.length ? {nextCursor: String(next)} : {}),
        }});
      }
    }
    return reply({accepted: true});
  }
  if (route === "/v1/sessions/s/events") {
    if (revoked) return reply({error: "Device revoked"}, 401);
    return reply({epoch: "fixture", cursor: events.length, status: detached ? "detached" : "idle", attached: !detached,
      root_registered: !removedRoot, execution_block: relocatedRoot ? "root_relocated" : null,
      has_saved_history: detached && savedAvailable,
      events: events.slice(Number(url.searchParams.get("after") || 0)), pending});
  }
  if (route === "/v1/sessions/s/saved-history") {
    assert(detached);
    const chunks = [];
    for await (const chunk of request) chunks.push(chunk);
    const {limit, cursor} = JSON.parse(Buffer.concat(chunks));
    const offset = Number(cursor || 0);
    const next = offset + limit;
    const saved = [...messages.slice(0, 51), {role: "fileMention",
      files: [{path: "D:/synthetic/Restored Ω.txt", skippedReason: "tooLarge"}]}, ...messages.slice(51)];
    return reply({source: "saved", messages: saved.slice(offset, next), totalMessages: saved.length,
      nextCursor: next < saved.length ? String(next) : null});
  }
  return reply({error: "Missing fixture route"}, 404);
});

async function main() {
  await new Promise(resolve => server.listen(0, "127.0.0.1", resolve));
  const browser = await chromium.launch({channel: "chrome", headless: true});
  try {
    const page = await browser.newPage({viewport: {width: 390, height: 844}, isMobile: true, hasTouch: true});
    page.setDefaultTimeout(8000);
    const errors = [];
    page.on("pageerror", error => errors.push(error.message));
    await page.goto(`http://127.0.0.1:${server.address().port}`);
    await page.context().grantPermissions(["clipboard-read", "clipboard-write"]);
    await page.getByRole("button", {name: "Files", exact: true}).tap();
    const copyPath = page.getByRole("button", {name: "Copy qualified path"});
    for (const [target, expected] of [[root, "D:\\synthetic\\" + previewPath],
      [linuxRoot, linuxRoot.environment + ":" + linuxRoot.path + "/" + previewPath]]) {
      await page.locator("#root").selectOption(target.id);
      assert(await copyPath.isHidden());
      await page.getByRole("button", {name: previewPath}).tap();
      await copyPath.tap();
      await page.getByText("Qualified path copied.", {exact: true}).waitFor();
      assert.equal(await page.evaluate(() => navigator.clipboard.readText()), expected);
      assert(await page.locator("#file-editor").isHidden());
    }
    await page.getByRole("button", {name: "Up", exact: true}).tap();
    await page.getByRole("button", {name: previewPath}).waitFor();
    assert(await copyPath.isHidden());
    console.log("PASS Files-only preview copies exact Windows and named WSL paths");
    await page.locator("#root").selectOption(root.id);
    await page.getByRole("button", {name: /Synthetic transcript/}).tap();
    await page.getByRole("button", {name: "Files", exact: true}).tap();
    await page.getByRole("button", {name: previewPath}).tap();
    await page.getByRole("button", {name: "Reference in prompt"}).tap();
    assert.equal(await page.locator("#message").inputValue(), `@"${root.path}/${previewPath}"`);
    assert(await page.locator("#message").evaluate(el => el === document.activeElement));
    await page.locator("#message").fill("");
    console.log("PASS mobile file reference inserts an unsent OMP mention and focuses the draft");
    managing = true;
    await page.reload();
    await page.locator("#root").selectOption(linuxRoot.id);
    await page.getByRole("button", {name: "OMP management", exact: true}).tap();
    const inventory = page.locator("#management-inventory");
    const category = page.getByLabel("Inventory category");
    const search = page.getByLabel("Search inventory");
    await category.selectOption("settings");
    await page.getByText("1–40 of 43", {exact: true}).waitFor();
    assert.equal(await inventory.getByRole("listitem").count(), 40);
    await page.getByRole("button", {name: "Next results"}).tap();
    await inventory.getByText("fixture.option-41", {exact: true}).waitFor();
    assert.equal(await inventory.getByRole("listitem").count(), 3);
    await search.fill("searchable project");
    await inventory.getByText("safe.option", {exact: true}).waitFor();
    assert.doesNotMatch(await inventory.innerText(), /marker|auth.secret/);
    await category.selectOption("resources");
    await search.fill("external-skill discovered");
    await inventory.getByText("external-skill", {exact: true}).waitFor();
    assert.match(await inventory.innerText(), /\/remote\/skill\/SKILL.md/);
    await category.selectOption("mcp");
    await search.fill("external-mcp disabled");
    await inventory.getByText("external-mcp", {exact: true}).waitFor();
    assert.equal(await inventory.getByRole("button").count(), 0);
    await category.selectOption("plugins");
    await search.fill("demo enabled 1.2.3");
    await inventory.getByRole("button", {name: "Manage demo@fixture"}).tap();
    assert.equal(await page.locator("#plugin-action").inputValue(), "disable");
    assert.equal(await page.locator("#plugin-scope").inputValue(), "project");
    console.log("PASS mobile OMP management inventory searched scopes, discoveries, and default-enabled plugins");
    await page.getByRole("button", {name: "Providers", exact: true}).tap();
    await page.getByText("Stored OMP accounts", {exact: true}).tap();
    await page.getByRole("button", {name: "Discover sign-in providers"}).tap();
    await page.waitForFunction(() => document.querySelector("#provider-account-discovery option")?.value === "fixture-oauth");
    await page.getByLabel("Provider ID", {exact: true}).fill("fixture-oauth");
    const login = page.getByRole("button", {name: "Sign in to selected provider"});
    await login.tap();
    await page.getByText("Synthetic provider unavailable").waitFor();
    assert.deepEqual({provider: providerLogin.provider, workspace_id: providerLogin.workspace_id, root_id: providerLogin.root_id,
      path: providerLogin.expected_path, environment: providerLogin.expected_environment},
    {provider: "fixture-oauth", workspace_id: "w", root_id: linuxRoot.id, path: linuxRoot.path, environment: linuxRoot.environment});
    await page.getByRole("button", {name: "List stored accounts"}).tap();
    await page.getByLabel("Stored account", {exact: true}).selectOption({label: "Synthetic account"});
    const accountConfirmation = new Promise(resolve => page.once("dialog", async dialog => {
      const message = dialog.message();
      await dialog.accept();
      resolve(message);
    }));
    const removeCredential = page.getByRole("button", {name: "Remove selected credential"});
    await removeCredential.tap();
    const accountDescription = await accountConfirmation;
    assert(accountDescription.includes(linuxRoot.environment) && accountDescription.includes(linuxRoot.path));
    assert(accountDescription.includes("Synthetic account"));
    await page.getByText(/OMP removed the stored credential.*Another credential source/).waitFor();
    assert.deepEqual(providerRemoval, {workspace_id: "w", root_id: linuxRoot.id, action: "remove",
      provider: "fixture-oauth", credential_id: 23, revision: "a".repeat(64), confirmed: true,
      expected_path: linuxRoot.path, expected_environment: linuxRoot.environment});
    assert(await removeCredential.isDisabled());
    console.log("PASS mobile provider account picker confirmed the selected account and WSL root");
    for (const [field, value] of Object.entries({url: "http://127.0.0.1:9012/compat", model: "fallback", context: "8192", tokens: "1024"})) {
      await page.locator(`#provider-${field}`).fill(value);
    }
    await page.getByLabel("Discover additional models from the API endpoint").check();
    await page.getByLabel("Endpoint requires no API key").check();
    assert(await page.locator("#provider-key").isDisabled());
    page.once("dialog", dialog => dialog.accept());
    await page.getByRole("button", {name: "Save custom provider"}).tap();
    await page.getByText("Custom provider saved.", {exact: true}).waitFor();
    assert.equal(customSave.api_key, "");
    assert(customSave.discover_models && customSave.no_auth);
    assert.equal(await page.locator("#provider-model").inputValue(), "fallback");
    assert.equal(await page.locator("#provider-models").inputValue(), "omp-gui-custom/discovered");
    console.log("PASS mobile keyless discovery requested and kept the fallback model separate from the catalog");
    await page.locator("#provider-model").fill("");
    assert(await page.locator("#provider-fallback-limits").isHidden());
    page.once("dialog", dialog => dialog.accept());
    const [discovery] = await Promise.all([
      page.waitForResponse(result => result.url().endsWith("/v1/providers/custom")),
      page.getByRole("button", {name: "Save custom provider"}).tap(),
    ]);
    assert.equal(discovery.status(), 200);
    assert.equal(customSave.model_id, "");
    assert(!("context_window" in customSave) && !("max_tokens" in customSave));
    console.log("PASS mobile submitted discovery without a fallback model or limits");
    await page.getByRole("button", {name: "Engine", exact: true}).tap();
    await page.getByRole("button", {name: "Check OMP version and releases"}).tap();
    const confirmation = new Promise(resolve => page.once("dialog", async dialog => {
      const message = dialog.message();
      await dialog.accept();
      resolve(message);
    }));
    await page.getByRole("button", {name: "Update through Bun…"}).tap();
    const description = await confirmation;
    assert(description.includes(linuxRoot.environment) && description.includes(linuxRoot.path));
    assert(description.includes("@oh-my-pi/pi-natives-linux-x64@19.3.0"));
    await page.locator("#engine-change").getByText(/Bun update.*Fixture.*running/).waitFor();
    assert(await page.locator("#engine-install").isDisabled());
    await page.getByText("Host shutdown", {exact: true}).tap();
    await page.getByRole("button", {name: "Preview shutdown"}).tap();
    await page.locator("#shutdown-affected").getByText(/Bun update.*Fixture.*Running/).waitFor();
    assert(await page.getByRole("button", {name: "Shut down host", exact: true}).isHidden());
    bunUpdated = true;
    await page.locator("#engine-change").getByText(/Bun update.*Fixture.*completed/).waitFor();
    await page.locator("#engine-details").getByText(/19\.3\.0.*omp/).waitFor();
    assert(await page.locator("#engine-install").isEnabled());
    await page.getByRole("button", {name: "Preview shutdown"}).tap();
    await page.getByRole("button", {name: "Shut down host", exact: true}).waitFor();
    console.log("PASS mobile recovered the reviewed WSL Bun update after its POST response was lost");
    await page.getByRole("button", {name: "Session", exact: true}).tap();
    await page.locator("#root").selectOption(root.id);
    historyRequests.length = 0;
    await page.getByRole("button", {name: /Synthetic transcript/}).tap();
    const transcript = page.locator("#messages");
    const firstStart = performance.now();
    emit({type: "response", id: "host:history", command: "get_messages_page", success: true,
      data: {messages: messages.slice(0, 128), nextCursor: "stale-fixture-cursor", totalMessages: messages.length}});
    await transcript.getByText(/Synthetic row #2999/).waitFor();
    const firstMs = performance.now() - firstStart;
    assert.deepEqual(historyRequests.slice(0, 2), [{limit: 128, cursor: "stale-fixture-cursor"}, {limit: 128}]);
    assert.equal(historyRequests.length, 25);
    assert.equal(await transcript.locator("article").count(), 150);
    const controls = page.getByText("Session controls", {exact: true});
    await controls.tap();
    const mcpCheck = page.getByRole("button", {name: "Test MCP connection", exact: true});
    const reauthCopy = page.getByRole("button", {name: "Copy OAuth reauthorization command"});
    await page.getByLabel("Configured MCP server name").fill("fixture:auth");
    await mcpCheck.tap();
    await page.locator("#mcp-check-result").getByText(/HTTP 401/).waitFor();
    await reauthCopy.tap();
    await page.getByText("OAuth reauthorization command copied.", {exact: true}).waitFor();
    assert.equal(await page.evaluate(() => navigator.clipboard.readText()), "/mcp reauth fixture:auth");
    await page.getByLabel("Configured MCP server name").fill("fixture-missing");
    await mcpCheck.tap();
    await page.locator("#mcp-check-result").getByText(/did not find/).waitFor();
    await reauthCopy.waitFor({state: "hidden"});
    await controls.tap();
    console.log("PASS mobile MCP check copied the OAuth command and cleared it after a subsequent result");
    await transcript.evaluate(list => {
      const text = list.children[143].querySelector("p").firstChild;
      document.getSelection().setBaseAndExtent(text, 0, text, 22);
      window.selectionFixture = {text, value: document.getSelection().toString()};
    });
    const selected = () => page.evaluate(() => {
      const {text, value} = window.selectionFixture;
      const selection = document.getSelection();
      return text.isConnected && selection.anchorNode === text && selection.toString() === value;
    });
    const updateStart = performance.now();
    emit({type: "message_start", messageId: "live", message: {role: "assistant", content: "A streamed reply"}});
    await transcript.getByText("A streamed reply", {exact: true}).waitFor();
    const updateMs = performance.now() - updateStart;
    assert(await selected());
    assert.equal(await transcript.locator("article").count(), 150);
    await transcript.evaluate(list => {
      const text = list.lastElementChild.querySelector("p").firstChild;
      document.getSelection().setBaseAndExtent(text, 0, text, 10);
      window.selectionFixture = {text, value: document.getSelection().toString()};
    });
    emit({type: "message_update", messageId: "live", message: {role: "assistant"},
      assistantMessageEvent: {type: "text_delta", delta: " appended"}});
    await transcript.getByText("A streamed reply appended", {exact: true}).waitFor();
    assert(await selected());
    const rich = "## Fixture heading\n\n- **bold item**\n\n```text\nfixture code\n```\n\n" +
      "[External docs](https://example.invalid/manual) ![Fixture image](https://example.invalid/image.png) " +
      "[Local API](/v1/sessions) [Unsafe scheme](javascript:void%280%29) <b>raw HTML</b>";
    const external = [];
    page.on("request", request => {
      if (request.url().startsWith("https://example.invalid/")) external.push(request.url());
    });
    emit({type: "message_start", messageId: "markdown", message: {role: "assistant", content: rich}});
    const markdown = transcript.locator(".message-markdown").filter({hasText: "Fixture heading"});
    await markdown.waitFor();
    await page.locator("#event-details").evaluate(details => { details.open = true; });
    await markdown.evaluate(node => {
      const text = node.querySelector("p").firstChild;
      document.getSelection().setBaseAndExtent(text, 3, text, 18);
      window.selectionFixture = {text, value: document.getSelection().toString()};
    });
    emit({type: "message_end", messageId: "markdown", message: {role: "assistant", content: rich}});
    await page.waitForFunction(() => document.getElementById("events").textContent.split("\n")
      .some(line => line.includes('"type":"message_end"') && line.includes('"messageId":"markdown"')));
    assert(await selected());
    await page.locator("#event-details").evaluate(details => { details.open = false; });
    await page.evaluate(() => document.getSelection().removeAllRanges());
    await markdown.getByRole("heading", {name: "Fixture heading"}).waitFor();
    assert.equal(await markdown.locator("pre code").innerText(), "fixture code\n");
    assert.equal(await markdown.locator("li strong").innerText(), "bold item");
    const externalLink = markdown.getByRole("link", {name: "External docs"});
    assert.equal(await externalLink.getAttribute("href"), "https://example.invalid/manual");
    assert.equal(await externalLink.getAttribute("rel"), "noopener noreferrer");
    assert.equal(await markdown.locator("a").count(), 1);
    assert.equal(await markdown.locator("img,b").count(), 0);
    assert.deepEqual(external, []);
    emit({type: "message_end", messageId: "call", message: {role: "assistant", content: [
      {type: "toolCall", id: "fixture-read", name: "read", arguments: {path: "synthetic.txt"}},
    ]}});
    emit({type: "tool_execution_start", toolCallId: "fixture-read", toolName: "read"});
    await page.getByText("Running tools · read", {exact: true}).waitFor();
    emit({type: "tool_execution_end", toolCallId: "fixture-read", toolName: "read", isError: true});
    emit({type: "message_end", messageId: "result", message: {role: "toolResult", toolName: "read",
      toolCallId: "fixture-read", isError: true, content: [{type: "text", text: "File unavailable"}]}});
    const call = transcript.locator("details", {has: page.getByText("Tool call · read", {exact: true})});
    const result = transcript.locator("article", {has: page.getByText("read · Failed", {exact: true})});
    await result.waitFor();
    assert(await page.locator("#running-tools").isHidden());
    assert(await transcript.getByText("A streamed reply appended", {exact: true}).isVisible());
    await call.locator("summary").tap();
    assert.match(await call.locator("pre").innerText(), /"path": "synthetic.txt"/);
    await result.locator("summary").tap();
    assert.equal(await result.locator("pre").innerText(), "File unavailable");
    emit({type: "command_output", text: "MCP commands\n/mcp test <name>"});
    emit({type: "message_end", messageId: "file-mention", message: {role: "fileMention",
      files: [{path: "D:/synthetic/Referenced Ω.txt", content: "fixture-file-body"},
        {path: "D:/synthetic/binary.bin", skippedReason: "binary"}]}});
    await page.locator("#messages").getByText(/Referenced Ω\.txt/).waitFor();
    assert.match(await page.locator("#messages").innerText(), /contents omitted: binary file/);
    assert.doesNotMatch(await page.locator("#messages").innerText(), /fixture-file-body/);
    const commandText = page.locator("#command-output-text");
    await page.waitForFunction(() => document.getElementById("command-output-text").textContent.includes("/mcp test <name>"));
    await commandText.waitFor();
    assert.equal(await commandText.textContent(), "MCP commands\n/mcp test <name>");
    assert.equal(await commandText.evaluate(node => {
      const selection = document.getSelection();
      selection.setBaseAndExtent(node.firstChild, 0, node.firstChild, 12);
      return selection.toString();
    }), "MCP commands");
    assert(await transcript.getByText("MCP commands").count() === 0);
    branchMessages = [{role: "assistant", content: "Branch selected from desktop"}];
    emit({type: "response", id: "desktop-navigation", command: "navigate_tree", success: true,
      data: {cancelled: false, editorText: "Desktop draft only"}});
    await transcript.getByText("Branch selected from desktop", {exact: true}).waitFor();
    assert.equal(await transcript.locator("article").count(), 1);
    assert.equal(await page.locator("#message").inputValue(), "");
    const beforeReload = engineStateRequests;
    draftText = "Fixture draft stored only on the host";
    pending = [{id: "fixture-reload-form", method: "form", html:
      '<form><label>Fixture answer<input name="answer" required pattern="[A-Z]{2}"></label>' +
      '<label for="detail">Fixture detail</label><input id="detail" name="detail" readonly value="Pinned">' +
      '<label>Threshold<input name="threshold" type="number" min="1" max="5" required></label>' +
      '<label>Region<select name="region"><optgroup disabled><option value="blocked">Blocked</option></optgroup>' +
      '<option value="open" selected>Open</option></select></label>' +
      '<fieldset disabled><label>Unavailable<input name="unavailable" required></label></fieldset></form>'}];
    await page.reload();
    await transcript.getByText("Branch selected from desktop", {exact: true}).waitFor();
    await page.waitForFunction(text => document.getElementById("message").value === text, draftText);
    const extension = page.locator("#extensions");
    const answerField = extension.getByRole("textbox", {name: "Fixture answer", exact: true});
    const detailField = extension.getByRole("textbox", {name: "Fixture detail", exact: true});
    await answerField.waitFor();
    assert.equal(await detailField.inputValue(), "Pinned");
    assert.equal(await detailField.isEditable(), false);
    assert.equal(await extension.getByRole("option", {name: "Blocked"}).isDisabled(), true);
    assert.equal(await extension.getByRole("textbox", {name: "Unavailable"}).count(), 0);
    const threshold = extension.getByRole("spinbutton", {name: "Threshold"});
    await answerField.fill("wrong");
    await threshold.fill("7");
    assert.equal(await answerField.evaluate(input => input.validity.patternMismatch), true);
    assert.equal(await threshold.evaluate(input => input.validity.rangeOverflow), true);
    await answerField.fill("OK");
    await threshold.fill("2.5");
    const [extensionReply] = await Promise.all([
      page.waitForRequest(request => request.url().endsWith("/v1/sessions/s/actions") &&
        request.postDataJSON()?.action === "extension_ui_response"),
      extension.getByRole("button", {name: "Reply"}).tap(),
    ]);
    assert.deepEqual(extensionReply.postDataJSON().data, {
      id: "fixture-reload-form", data: {answer: "OK", detail: "Pinned", threshold: "2.5", region: "open"},
    });
    assert.equal(await page.locator("#root").inputValue(), root.id);
    assert.equal(engineStateRequests, beforeReload, "reload must read the attached engine without requesting attachment");
    const stored = await page.evaluate(() => JSON.parse(sessionStorage.getItem("omp-gui.tab-navigation")));
    assert.deepEqual(stored, {device: "fixture-device", workspace: "w", root: root.id, session: session.id, view: "session"});
    console.log("PASS reload restored the selected session and host draft with only opaque identifiers saved in the tab");
    pending = [];
    detached = true;
    await page.locator("#session-status").getByText("detached", {exact: true}).waitFor();
    await page.locator("#session-history summary").tap();
    await page.getByRole("button", {name: "Load saved transcript"}).tap();
    await page.locator("#history-transcript").getByText(/Synthetic row #49 /).waitFor();
    console.log("PASS an already open writable tab followed peer detachment and browsed saved history");
    savedAvailable = false;
    events.length = 0;
    await page.getByRole("button", {name: "Files", exact: true}).tap();
    await page.reload();
    await page.locator("#view-files").waitFor();
    await page.getByRole("button", {name: "Session", exact: true}).tap();
    await page.locator("#session-status").getByText("detached", {exact: true}).waitFor();
    assert.equal(await page.locator("#session-title").textContent(), session.name);
    assert.equal(engineStateRequests, beforeReload, "reload must not start a detached engine with no history");
    console.log("PASS reload restored the Files tab and kept a detached session without history stopped");
    savedAvailable = true;
    revoked = true;
    await page.locator("#workbench").waitFor({state: "hidden"});
    assert.equal(await transcript.locator("article").count(), 0);
    assert.equal(await commandText.textContent(), "");
    assert.equal(await page.evaluate(() => sessionStorage.getItem("omp-gui.tab-navigation")), null);
    assert.deepEqual(errors, []);
    console.log(`PASS Chrome ${browser.version()}, 3,000 rows with 150 mounted. Selection survived append and streaming delta.`);
    console.log(`Visible fixture snapshot ${Math.round(firstMs)} ms, next update ${Math.round(updateMs)} ms. Includes polling.`);
    console.log("PASS tool arguments and failed output expand in the conversation");
    console.log("PASS command output is selectable session text and clears on revocation");
    console.log("PASS completed assistant Markdown renders code and safe links after text selection clears");
    await page.close();
    viewing = true;
    detached = false;
    revoked = false;
    branchMessages = messages;
    events.length = historyRequests.length = 0;
    const viewer = await browser.newPage({viewport: {width: 390, height: 844}, isMobile: true, hasTouch: true});
    viewer.setDefaultTimeout(8000);
    viewer.on("pageerror", error => errors.push(error.message));
    await viewer.goto(`http://127.0.0.1:${server.address().port}`);
    await viewer.getByRole("button", {name: /Synthetic transcript/}).tap();
    await viewer.locator("#messages").getByText(/Synthetic row #2999/).waitFor();
    assert.equal(historyRequests.length, 24);
    assert(await viewer.locator("#composer").isHidden());
    await viewer.locator("#session-history summary").tap();
    assert(await viewer.locator("#fork-session").isHidden());
    assert(await viewer.locator("#export-session").isHidden());
    await viewer.getByRole("button", {name: "Load transcript"}).tap();
    await viewer.locator("#history-transcript").getByText(/Synthetic row #49 /).waitFor();
    await viewer.getByRole("button", {name: "Next page"}).tap();
    await viewer.locator("#history-transcript").getByText(/Synthetic row #50 /).waitFor();
    branchMessages = [{role: "assistant", content: "Updated branch for View device"}];
    emit({type: "response", id: "other-navigation", command: "navigate_tree", success: true,
      data: {cancelled: false}});
    await viewer.locator("#messages").getByText("Updated branch for View device", {exact: true}).waitFor();
    assert(await viewer.locator("#history-transcript").isHidden());
    assert.equal(await viewer.locator("#messages article").count(), 1);
    assert.deepEqual(errors, []);
    console.log("PASS View device restored and browsed history without session controls");
    console.log("PASS writable and View-only browsers followed another client's OMP branch change");
    await viewer.close();
    detached = true;
    events.length = 0;
    const saved = await browser.newPage({viewport: {width: 390, height: 844}, isMobile: true, hasTouch: true});
    saved.setDefaultTimeout(8000);
    saved.on("pageerror", error => errors.push(error.message));
    await saved.goto(`http://127.0.0.1:${server.address().port}`);
    await saved.getByRole("button", {name: /Synthetic transcript/}).tap();
    await saved.locator("#session-history summary").tap();
    await saved.getByRole("button", {name: "Load saved transcript"}).tap();
    await saved.locator("#history-transcript").getByText(/Synthetic row #49 /).waitFor();
    await saved.getByRole("button", {name: "Next page"}).tap();
    await saved.locator("#history-transcript").getByText(/Synthetic row #50 /).waitFor();
    await saved.locator("#history-transcript").getByText(/Restored Ω\.txt \(contents omitted: too large\)/).waitFor();
    assert(await saved.locator("#composer").isHidden());
    assert.deepEqual(errors, []);
    console.log("PASS View device browsed saved transcript pages with engine detached");
    await saved.close();
    viewing = false;
    relocatedRoot = true;
    const moved = await browser.newPage({viewport: {width: 390, height: 844}, isMobile: true, hasTouch: true});
    moved.setDefaultTimeout(8000);
    await moved.goto(`http://127.0.0.1:${server.address().port}`);
    await moved.getByRole("button", {name: /Synthetic transcript/}).tap();
    await moved.locator("#session-root-status").getByText(/original checkout/).waitFor();
    assert.match(await moved.locator("#root option:checked").textContent(), /Original root.*D:\/synthetic/);
    assert(await moved.locator("#composer").isHidden());
    assert(await moved.getByRole("button", {name: "Files", exact: true}).isHidden());
    await moved.locator("#session-history summary").tap();
    await moved.getByRole("button", {name: "Load saved transcript", exact: true}).tap();
    await moved.locator("#history-transcript").getByText(/Synthetic row #49 /).waitFor();
    await moved.getByRole("button", {name: "Open registered checkout"}).tap();
    assert.equal(await moved.locator("#root option:checked").textContent(), "D:/replacement");
    assert.equal(await moved.locator("#session-title").textContent(), "Choose a session");
    assert(await moved.getByRole("button", {name: "Files", exact: true}).isVisible());
    await moved.close();
    relocatedRoot = false;
    console.log("PASS relocated root kept the original history visible until the user explicitly opened the registered checkout");
    removedRoot = true;
    const retired = await browser.newPage({viewport: {width: 390, height: 844}, isMobile: true, hasTouch: true});
    retired.setDefaultTimeout(8000);
    retired.on("pageerror", error => errors.push(error.message));
    await retired.goto(`http://127.0.0.1:${server.address().port}`);
    await retired.locator("#session-search").fill("Synthetic transcript");
    await retired.getByRole("button", {name: /Synthetic transcript/}).tap();
    await retired.locator("#session-root-status").getByText(/root was removed/).waitFor();
    assert.equal(await retired.locator("#root").inputValue(), root.id);
    assert.equal(await retired.locator("#workspace option:checked").textContent(), "Synthetic · Root");
    assert(await retired.locator("#composer").isHidden());
    assert(await retired.getByRole("button", {name: "Files", exact: true}).isHidden());
    await retired.locator("#refresh").click();
    await retired.locator("#session-history summary").tap();
    await retired.getByRole("button", {name: "Load saved transcript"}).tap();
    await retired.locator("#history-transcript").getByText(/Synthetic row #49 /).waitFor();
    assert.equal(await retired.locator("#root").inputValue(), root.id);
    assert.deepEqual(errors, []);
    console.log("PASS writable browser kept a removed root selected and opened its saved history");
    deviceId = "new-fixture-device";
    await retired.reload();
    await retired.locator("#session-title").getByText("Choose a session", {exact: true}).waitFor();
    await retired.waitForFunction(() => document.getElementById("root").value === "linux" &&
      sessionStorage.getItem("omp-gui.tab-navigation") === null);
    assert.deepEqual(errors, []);
    console.log("PASS a different device lease ignored a previous lease’s tab selection");
  } finally {
    await browser.close();
  }
}

main().catch(error => {
  console.error(error);
  process.exitCode = 1;
}).finally(() => server.close());
