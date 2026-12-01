const assert = require("node:assert/strict");
const {mkdir, readFile} = require("node:fs/promises");
const {join} = require("node:path");
const {randomUUID} = require("node:crypto");
const {execFileSync} = require("node:child_process");
const {chromium} = require("playwright");

async function waitFor(read, label) {
  for (let attempt = 0; attempt < 60; attempt++) {
    const result = await read();
    if (result) return result;
    await new Promise(resolve => setTimeout(resolve, 350));
  }
  throw new Error(`Timed out waiting for ${label}.`);
}

async function savedSession(local, openSession, reloadPending, checkMcp) {
  const [workspace] = await (await local("/v1/workspaces")).json();
  const name = "Synthetic Android OMP handoff " + randomUUID().slice(0, 5);
  const created = await local("/v1/sessions", "POST", {
    workspace_id: workspace.id, root_id: workspace.roots[0].id, name, model: "fixture/fixture-model",
  });
  assert.equal(created.status, 200);
  const session = await created.json();
  assert(!session.omp_file);
  await openSession(name);
  const route = "/v1/sessions/" + session.id;
  const events = async () => (await local(route + "/events")).json();
  const action = (kind, data) => local(route + "/actions", "POST", {id: randomUUID(), action: kind, data});
  await checkMcp({workspace, events, action});
  assert.equal((await action("prompt", {message: "Use the ask tool in the Android handoff fixture."})).status, 200);
  const dialog = await waitFor(async () => (await events()).pending[0], "saved session form");
  await reloadPending({name, route, events, dialog});
  await waitFor(async () => (await events()).events.some(row => row.event.type === "session_settled"), "OMP settlement");
  const row = async () => (await (await local("/v1/sessions")).json()).find(item => item.id === session.id);
  const path = await waitFor(async () => (await row()).omp_file, "canonical history file");
  assert.equal((await local(route + "/detach", "POST", {})).status, 200);
  return {id: session.id, name, path, row, events, action};
}

async function wslManagement(page, tap, local, distro, guestRoot) {
  const workspaceResponse = await local("/v1/workspaces", "POST", {
    project: "Synthetic LAN", name: "Android WSL management " + randomUUID().slice(0, 5),
    roots: [{path: guestRoot, environment: `wsl:${distro}`}],
  });
  assert.equal(workspaceResponse.status, 200, await workspaceResponse.clone().text());
  const workspace = await workspaceResponse.json();
  const [root] = workspace.roots;
  assert.equal(root.path, guestRoot);
  assert.equal(root.environment, `wsl:${distro}`);
  const navigation = page.locator("#navigation-toggle");
  if (await navigation.getAttribute("aria-expanded") === "false") await tap(navigation);
  await tap(page.locator("#refresh"));
  await page.locator(`#workspace option[value="${workspace.id}"]`).waitFor({state: "attached"});
  await page.locator("#workspace").selectOption(workspace.id);
  await tap(page.getByRole("button", {name: "OMP management", exact: true}));
  const label = `${workspace.name} · wsl:${distro} · ${guestRoot}`;
  await page.locator("#management-root").getByText(label, {exact: true}).waitFor();
  const prefix = `/v1/workspaces/${workspace.id}/roots/${root.id}/management`;
  const resource = page.locator("#management-resource");
  await tap(page.getByText("Resources", {exact: true}));
  await resource.waitFor();
  const name = `android-wsl-review-${workspace.id.slice(0, 8)}.md`;
  const content = "Synthetic Android WSL review fixture";
  const disk = `${guestRoot}/.omp/prompts/${name}`;
  const wsl = (...args) => execFileSync("wsl.exe", ["--distribution", distro, "--exec", ...args],
    {encoding: "utf8", timeout: 10000});
  const status = page.locator("#management-status");
  const input = page.locator("#resource-content");
  const save = resource.getByRole("button", {name: "Save resource", exact: true});
  const remove = resource.getByRole("button", {name: "Delete resource", exact: true});
  const write = async (control, expectedRevision) => {
    await input.blur();
    const [response, confirmation] = await Promise.all([
      page.waitForResponse(row => new URL(row.url()).pathname === `${prefix}/resource` &&
        row.request().method() === "POST"),
      page.waitForEvent("dialog"),
      tap(control),
    ]);
    assert.equal(response.status(), 200, await response.text());
    assert(confirmation.message().includes(label));
    const {searchParams} = new URL(response.url());
    assert.equal(searchParams.get("root_path"), guestRoot);
    assert.equal(searchParams.get("root_environment"), `wsl:${distro}`);
    const payload = response.request().postDataJSON();
    assert(payload.confirmed && payload.scope === "project");
    if (expectedRevision) assert.match(payload.revision, /^[a-f0-9]{64}$/);
    await status.getByText("Change saved.", {exact: true}).waitFor();
  };
  await page.getByLabel("Inventory category").selectOption("resources");
  await page.getByLabel("Search inventory").fill(name);
  await page.getByLabel("Search inventory").blur();
  const entry = page.locator("#management-inventory").getByRole("button", {name: `Open ${name}`, exact: true});
  const open = async expected => {
    await input.fill("");
    await tap(entry);
    await page.waitForFunction(text => document.querySelector("#resource-content").value === text, expected);
  };
  await page.locator("#resource-kind").selectOption("template");
  await page.locator("#resource-name").fill(name);
  await input.fill(content);
  await write(save, false);
  assert.equal(wsl("cat", "--", disk).trim(), content);
  await open(content);
  await input.fill(content + " updated");
  await write(save, true);
  assert.equal(wsl("cat", "--", disk).trim(), content + " updated");
  await open(content + " updated");
  await write(remove, true);
  wsl("test", "!", "-e", disk);
  await entry.waitFor({state: "detached"});
  console.log("PASS Android Chrome created, opened, revised and deleted a project template in WSL");
}

async function wslBunUpdate(page, tap, fixture) {
  const {distro, home, workspace_id, root_id} = fixture;
  const environment = `wsl:${distro}`;
  const navigation = page.locator("#navigation-toggle");
  if (await navigation.getAttribute("aria-expanded") === "false") await tap(navigation);
  await page.locator("#workspace").selectOption(workspace_id);
  await tap(page.getByRole("button", {name: "Engine", exact: true}));
  assert(await page.locator("#engine-path-form").isHidden());
  await page.locator("#engine-target").getByText(`${environment} · ${home}/workspace`, {exact: true}).waitFor();
  await tap(page.getByRole("button", {name: "Check OMP version and releases"}));
  const update = page.getByRole("button", {name: "Update through Bun…", exact: true});
  await update.waitFor({timeout: 45000});
  const [response, confirmation] = await Promise.all([
    page.waitForResponse(row => new URL(row.url()).pathname === "/v1/engine/bun-update" &&
      row.request().method() === "POST", {timeout: 180000}),
    page.waitForEvent("dialog"),
    tap(update),
  ]);
  const description = confirmation.message();
  for (const value of [environment, `${home}/workspace`, "/usr/local/bin/omp", "19.2.0", "19.3.0",
    "@oh-my-pi/pi-natives-linux-x64@19.3.0"]) assert(description.includes(value), description);
  const posted = response.request().postDataJSON();
  assert.equal(posted.workspace_id, workspace_id);
  assert.equal(posted.root_id, root_id);
  assert.equal(posted.confirmed, true);
  assert.equal(response.status(), 200, await response.text());
  assert.equal((await response.json()).engine.version, "19.3.0");
  await page.locator("#engine-details").getByText(/^19\.3\.0 · external WSL installation/).waitFor();
  const guest = (...args) => execFileSync("wsl.exe", ["--distribution", distro, "--exec", ...args],
    {encoding: "utf8", timeout: 10000});
  for (const name of ["pi-coding-agent", "pi-natives", "pi-natives-linux-x64"]) {
    const manifest = `${home}/global/node_modules/@oh-my-pi/${name}/package.json`;
    assert.equal(JSON.parse(guest("cat", "--", manifest)).version, "19.3.0");
  }
  assert.equal(guest("cat", "--", `${home}/agent/fixture.txt`), "Keep this synthetic OMP profile\n");
  console.log("PASS Android Chrome confirmed a real WSL Bun upgrade over trusted LAN HTTPS with Admin and View permissions");
}

async function main() {
  const [scratch, port, distro, guestRoot] = process.argv.slice(2);
  assert(scratch && /^\d+$/.test(port || ""), "Pass the running LAN fixture directory and forwarded Chrome debug port.");
  assert((!distro && !guestRoot) || (distro && /^\/tmp\/omp-android-[A-Za-z0-9]{8}$/.test(guestRoot || "")),
    "For WSL acceptance, pass a disposable distro and root created with mktemp -d /tmp/omp-android-XXXXXXXX.");
  const fixture = JSON.parse(await readFile(join(scratch, "ready.json"), "utf8"));
  const host = JSON.parse(await readFile(join(scratch, "gui", "host.json"), "utf8"));
  assert(Number.isInteger(fixture.model_port), "Start the LAN fixture with the current harness.");
  const name = "Synthetic Android Admin";
  const scopes = fixture.wsl_bun ? ["view", "admin"] : ["view", "admin", "terminal", "session_actions"];
  const local = (route, method = "GET", body) => fetch(host.url + route, {
    method, headers: {Authorization: "Bearer " + host.token, "Content-Type": "application/json"},
    body: body === undefined ? undefined : JSON.stringify(body),
  });
  const browser = await chromium.connectOverCDP(`http://127.0.0.1:${port}`);
  const context = browser.contexts()[0];
  const page = context.pages().find(candidate => candidate.url().split("#")[0] === fixture.origin + "/");
  assert(page, "Open the trusted fixture origin in Android Chrome before running the test.");
  const devtools = await context.newCDPSession(page);
  page.setDefaultTimeout(20000);
  let device;
  const tap = async locator => {
    await locator.scrollIntoViewIfNeeded();
    const box = await locator.boundingBox();
    assert(box, "Android touch target is not visible.");
    await devtools.send("Input.dispatchTouchEvent", {type: "touchStart",
      touchPoints: [{x: box.x + box.width / 2, y: box.y + box.height / 2}]});
    await devtools.send("Input.dispatchTouchEvent", {type: "touchEnd", touchPoints: []});
  };
  page.on("dialog", dialog => dialog.type() === "confirm" ? dialog.accept() : dialog.dismiss());
  try {
    const document = await page.reload({waitUntil: "domcontentloaded"});
    assert.equal(document.status(), 200);
    assert.equal((await document.securityDetails()).issuer, fixture.tls_issuer || "OMP disposable LAN acceptance CA");
    assert(await page.evaluate(() => window.isSecureContext));

    const invite = await local("/v1/remote/invites", "POST");
    assert.equal(invite.status, 201);
    const {url} = await invite.json();
    assert(url.startsWith(fixture.origin + "/#pair="));
    await page.goto(url);
    await page.reload({waitUntil: "domcontentloaded"});
    await page.locator("#device-name").fill(name);
    await tap(page.getByRole("button", {name: "Request pairing"}));
    await page.locator("#challenge").waitFor();
    const pairings = (await (await local("/v1/remote")).json()).pairings;
    const pending = pairings.find(row => row.name === name && row.status === "pending");
    assert(pending, "The host did not receive the Android invitation.");
    const code = (await page.locator("#pair-code").innerText()).trim();
    assert.equal((await local("/v1/remote/pairings/" + pending.id + "/approve", "POST", {code, scopes})).status, 200);
    await page.locator("#workbench").waitFor();
    device = (await (await local("/v1/remote")).json()).devices.find(row => row.name === name);
    assert(device, "The host did not issue the Android lease.");
    assert.deepEqual([...device.scopes].sort(), [...scopes].sort());

    if (fixture.wsl_bun) {
      await wslBunUpdate(page, tap, fixture.wsl_bun);
      return;
    }
    if (distro) {
      await wslManagement(page, tap, local, distro, guestRoot);
      return;
    }

    await tap(page.getByRole("button", {name: "Providers", exact: true}));
    const form = page.locator("#provider-form");
    await form.waitFor();
    if (fixture.account_fixture && await page.locator("#provider-accounts-panel").isVisible()) {
      await tap(page.getByText("Stored OMP accounts", {exact: true}));
      const provider = page.getByLabel("Provider ID", {exact: true});
      await provider.fill("fixture-android-account");
      await provider.blur();
      const list = page.getByRole("button", {name: "List stored accounts"});
      await tap(list);
      const account = page.getByLabel("Stored account", {exact: true});
      await account.locator("option").filter({hasText: /API key #/}).waitFor({state: "attached"});
      assert.doesNotMatch(await account.textContent(), /synthetic-android-stored-key/);
      await tap(page.getByRole("button", {name: "Remove selected credential"}));
      await page.getByText(/OMP removed the stored credential/).waitFor();
      await tap(list);
      await account.locator("option").filter({hasText: "No stored accounts"}).waitFor({state: "attached"});
      console.log("PASS Android Chrome removed a stored OMP API key over trusted LAN HTTPS");

      const hello = await (await local("/v1/hello")).json();
      if (hello.capabilities.includes("provider-login-target")) {
        await tap(page.getByRole("button", {name: "Discover sign-in providers"}));
        await page.locator('#provider-account-discovery option[value="fixture-android-login"]').waitFor({state: "attached"});
        await provider.fill("fixture-android-login");
        await provider.blur();
        const [opened] = await Promise.all([
          page.waitForResponse(result => result.url().endsWith("/v1/terminals/provider-login")),
          tap(page.getByRole("button", {name: "Sign in to selected provider"})),
        ]);
        assert.equal(opened.status(), 200);
        const terminal = await opened.json();
        assert.equal(terminal.provider, "fixture-android-login");
        await page.waitForFunction(() => document.querySelector("#terminal-target")?.textContent.includes("fixture-android-login"));
        await page.waitForFunction(() => document.querySelector("#terminal-surface .xterm-rows")?.textContent.includes("Enter the synthetic Android sign-in word"));
        const line = page.getByRole("textbox", {name: "Terminal line"});
        await line.fill("fixture-approve");
        await line.blur();
        await tap(page.getByRole("button", {name: "Send line", exact: true}));
        await page.waitForFunction(() => document.querySelector("#terminal-surface .xterm-rows")?.textContent.includes("Credentials saved to"));
        const metadata = {workspace_id: terminal.workspace_id, root_id: terminal.root_id,
          action: "list", provider: terminal.provider};
        const saved = await (await local("/v1/providers/accounts", "POST", metadata)).json();
        assert.equal(saved.accounts.length, 1);
        assert.doesNotMatch(JSON.stringify(saved), /synthetic-android-sign-in-key/);
        await tap(page.getByRole("button", {name: "Remove terminal", exact: true}));
        await tap(page.getByRole("button", {name: "Providers", exact: true}));
        await form.waitFor();
        console.log("PASS Android Chrome targeted an OMP provider, submitted its terminal prompt and stored the credential");
      }
    }
    const status = page.locator("#providers-status");
    const save = form.getByRole("button", {name: "Save custom provider"});
    const selector = "omp-gui-custom/fixture-model";
    for (const credential of ["synthetic-android-initial", "synthetic-android-rotated"]) {
      for (const [field, value] of Object.entries({
        url: `http://127.0.0.1:${fixture.model_port}/v1`,
        model: "fixture-model", context: "32768", tokens: "1024", key: credential,
      })) await page.locator("#provider-" + field).fill(value);
      await page.locator("#provider-key").blur();
      const [result] = await Promise.all([
        page.waitForResponse(res => res.url().endsWith("/v1/providers/custom") && res.request().method() === "POST"),
        tap(save),
      ]);
      assert.equal(result.status(), 200);
      assert(!(await result.text()).includes(credential));
      await status.getByText("Custom provider saved.", {exact: true}).waitFor();
      assert.equal(await page.locator("#provider-key").inputValue(), "");
    }
    await page.locator("#provider-models").selectOption(selector);
    await page.locator("#provider-check").click();
    await status.getByText(`OMP completed the check for ${selector}.`, {exact: true}).waitFor();
    await page.locator("#provider-remove").click();
    await status.getByText("Custom provider removed.", {exact: true}).waitFor();
    assert.equal(await page.locator(`#provider-models option[value="${selector}"]`).count(), 0);
    console.log("PASS Android Chrome provider create, credential rotation, OMP connection check and removal");

    if (await page.locator("#provider-discovery-controls").isVisible()) {
      const discoveryOnly = (await (await local("/v1/hello")).json()).capabilities.includes("provider-discovery-only");
      for (const [field, value] of Object.entries({
        url: `http://127.0.0.1:${fixture.model_port}/fixture-catalog`,
        ...(!discoveryOnly && {model: "fallback-model", context: "32768", tokens: "1024"}),
      })) await page.locator("#provider-" + field).fill(value);
      await page.locator(discoveryOnly ? "#provider-url" : "#provider-tokens").blur();
      await tap(page.getByLabel("Discover additional models from the API endpoint"));
      await tap(page.getByLabel("Endpoint requires no API key"));
      if (discoveryOnly) assert(await page.locator("#provider-fallback-limits").isHidden());
      assert(await page.locator("#provider-key").isDisabled());
      await tap(save);
      await status.getByText("Custom provider saved.", {exact: true}).waitFor();
      await page.locator("#provider-models").selectOption(selector);
      await tap(page.locator("#provider-check"));
      await status.getByText(`OMP completed the check for ${selector}.`, {exact: true}).waitFor();
      await tap(page.locator("#provider-remove"));
      await status.getByText("Custom provider removed.", {exact: true}).waitFor();
      console.log("PASS Android Chrome configured keyless discovery and checked a model discovered by OMP");
    }

    await tap(page.getByRole("button", {name: "Terminal", exact: true}));
    const [resize] = await Promise.all([
      page.waitForResponse(res => res.url().endsWith("/resize") && res.request().method() === "POST"),
      tap(page.getByRole("button", {name: "Open terminal", exact: true})),
    ]);
    assert.equal(resize.status(), 200);
    const input = page.getByRole("textbox", {name: "Terminal line"});
    const send = async (text, button = "Send line") => {
      await input.fill(text);
      await input.blur();
      await tap(page.getByRole("button", {name: button, exact: true}));
    };
    await send("Write-Output ('OMP_' + 'ANDROID_PTY')");
    await page.waitForFunction(() => [...document.querySelectorAll("#terminal-surface .xterm-rows > div")]
      .some(row => row.textContent.trim() === "OMP_ANDROID_PTY"));
    await send("Start-Sleep -Seconds 30");
    const [interrupted] = await Promise.all([
      page.waitForResponse(res => res.url().endsWith("/input") && res.request().postDataJSON()?.text?.includes("\x03")),
      page.getByRole("button", {name: "Ctrl+C", exact: true}).click(),
    ]);
    assert.equal(interrupted.status(), 200);
    await send("exit 7");
    const terminalStatus = page.locator("#terminal-status");
    await terminalStatus.getByText("Terminal exited (7).", {exact: true}).waitFor();
    await page.getByRole("button", {name: "Remove terminal", exact: true}).click();
    await terminalStatus.getByText(/Terminal removed/).waitFor();
    console.log("PASS Android Chrome resized, wrote to, read from, interrupted and removed a real PowerShell ConPTY");

    const saved = await savedSession(local, async name => {
      await page.locator("#navigation-toggle").evaluate(button => {
        if (button.getAttribute("aria-expanded") === "false") button.click();
      });
      await page.locator("#refresh").click();
      await page.getByRole("button", {name: new RegExp(name)}).click();
      await page.locator("#session-status").getByText("idle", {exact: true}).waitFor();
    }, async ({name, route, events, dialog}) => {
      const draft = "Synthetic draft restored from the host after reload";
      await page.locator("#extensions").waitFor();
      await page.locator("#message").fill(draft);
      await waitFor(async () => (await (await local(route + "/draft")).json()).text === draft,
        "synchronized Android draft");
      await page.reload({waitUntil: "domcontentloaded"});
      await page.locator("#session-title").getByText(name, {exact: true}).waitFor();
      await page.locator("#extensions").waitFor();
      await page.waitForFunction(text => document.getElementById("message").value === text, draft);
      const current = await events();
      assert(current.attached && current.pending.some(item => item.id === dialog.id));
      const form = page.locator("#extensions");
      const answer = form.getByLabel("Fixture answer");
      const scope = form.getByLabel("Fixture scope");
      const limit = form.getByLabel("Fixture limit");
      assert.equal(await scope.inputValue(), "Synthetic Android workspace");
      assert.equal(await scope.isEditable(), false);
      await answer.fill("Invalid");
      await limit.fill("8");
      assert.equal(await answer.evaluate(input => input.validity.patternMismatch), true);
      assert.equal(await limit.evaluate(input => input.validity.rangeOverflow), true);
      await tap(form.getByRole("button", {name: "Reply", exact: true}));
      assert((await events()).pending.some(item => item.id === dialog.id));
      await answer.fill("Android handoff fixture");
      await limit.fill("2.5");
      await limit.blur();
      const [submitted] = await Promise.all([
        page.waitForResponse(response => response.url().endsWith(route + "/actions") &&
          response.request().postDataJSON()?.action === "extension_ui_response"),
        tap(form.getByRole("button", {name: "Reply", exact: true})),
      ]);
      assert.equal(submitted.status(), 200);
      assert.deepEqual(submitted.request().postDataJSON().data.data,
        {answer: "Android handoff fixture", scope: "Synthetic Android workspace", limit: "2.5"});
      console.log("PASS Android Chrome restored the draft and pending OMP form, kept its read-only value and rejected invalid input before replying");
    }, async ({workspace, events, action}) => {
      const name = "fixture:unauthorized";
      const route = `/v1/workspaces/${workspace.id}/roots/${workspace.roots[0].id}/management/config`;
      const definition = {scope: "project", kind: "mcp", key: name, confirmed: true};
      assert.equal((await local(route, "POST", {...definition,
        value: {type: "http", url: `http://127.0.0.1:${fixture.model_port}/fixture-mcp`}})).status, 200);
      try {
        assert.equal((await action("get_state", {})).status, 200);
        await waitFor(async () => (await events()).status === "idle", "attached MCP check session");
        const controls = page.getByText("Session controls", {exact: true});
        await tap(controls);
        await page.getByLabel("Configured MCP server name").fill(name);
        const submit = page.locator("#mcp-check-submit:enabled");
        await submit.waitFor();
        await tap(submit);
        await page.locator("#mcp-check-result").getByText(/Authentication failed.*HTTP 401/).waitFor();
        await tap(page.getByRole("button", {name: "Copy OAuth reauthorization command", exact: true}));
        await page.getByText("OAuth reauthorization command copied.", {exact: true}).waitFor();
        await tap(controls);
        console.log("PASS Android Chrome copied the reauthorization command after the real OMP HTTP 401 check");
      } finally {
        assert.equal((await local(route, "POST", {...definition, value: null})).status, 200);
      }
    });
    await page.locator("#session-status").getByText("detached", {exact: true}).waitFor();
    await tap(page.locator("#session-history summary"));
    await tap(page.getByRole("button", {name: "Load saved transcript", exact: true}));
    await page.locator("#history-transcript").getByText("Synthetic answer received.", {exact: true}).waitFor();
    assert.equal((await saved.events()).attached, false);
    console.log("PASS Android writable tab browsed history after a peer detached OMP without reattaching");
    await tap(page.getByRole("button", {name: "Open same saved history in OMP terminal"}));
    await waitFor(async () => (await (await local("/v1/terminals")).json())
      .find(row => row.session_id === saved.id), "saved session terminal registration");
    const expectScreen = text => page.waitForFunction(expected =>
      document.querySelector("#terminal-surface .xterm-rows")?.textContent.replace(/\s+/g, " ").includes(expected), text);
    await expectScreen("Synthetic answer received.");
    assert.equal((await saved.action("get_state", {})).status, 409);
    await send("/fixture-tui");
    await expectScreen("Fixture terminal control. Press q.");
    const [raw] = await Promise.all([
      page.waitForResponse(response => response.url().endsWith("/input") &&
        response.request().postDataJSON()?.text === "q"),
      send("q", "Send text"),
    ]);
    assert.equal(raw.status(), 200);
    await expectScreen("Fixture terminal control handled q");
    await send("/quit");
    await terminalStatus.getByText(/Terminal exited/).waitFor();
    await page.getByRole("button", {name: "Remove terminal", exact: true}).click();
    await terminalStatus.getByText(/Terminal removed/).waitFor();
    await page.getByRole("button", {name: "Session", exact: true}).click();
    await page.getByRole("button", {name: "Attach to workbench"}).click();
    await page.locator("#messages").getByText("Synthetic answer received.", {exact: true}).waitFor();
    assert.equal((await saved.row()).omp_file, saved.path);
    assert((await saved.events()).attached);
    console.log("PASS Android Chrome resumed the same OMP history, controlled the native extension, and handed it back to the workbench");

    await tap(page.getByRole("button", {name: "Terminal", exact: true}));
    const picker = page.locator("#terminal-shell");
    await picker.getByText("OMP CLI · fixture/fixture-model", {exact: true}).waitFor({state: "attached"});
    await picker.selectOption("omp");
    const [newTerminal] = await Promise.all([
      page.waitForResponse(response => new URL(response.url()).pathname === "/v1/terminals" &&
        response.request().method() === "POST"),
      tap(page.getByRole("button", {name: "Open terminal", exact: true})),
    ]);
    assert.equal(newTerminal.status(), 200);
    const independent = await newTerminal.json();
    assert.equal(independent.model, "fixture/fixture-model");
    assert.equal(independent.session_id, null);
    assert.equal(independent.root_id, (await saved.row()).root_id);
    const independentOutput = async () => Buffer.from((await (await local(
      `/v1/terminals/${independent.id}`)).json()).bytes).toString("utf8").replace(/\x1b\[[0-?]*[ -/]*[@-~]/g, "");
    await waitFor(async () => /fixture-model|Fixture Model/.test(await independentOutput()), "independent terminal model");
    await send("/mcp help");
    await waitFor(async () => (await independentOutput()).includes("PgUp/PgDn scroll"), "independent terminal command output");
    assert((await saved.events()).attached);
    assert(!(await independentOutput()).includes("Synthetic answer received."));
    await tap(page.getByRole("button", {name: "Stop terminal", exact: true}));
    const remove = page.getByRole("button", {name: "Remove terminal", exact: true});
    await remove.waitFor();
    await remove.click();
    await terminalStatus.getByText(/Terminal removed/).waitFor();
    await tap(page.getByRole("button", {name: "Session", exact: true}));
    console.log("PASS Android Chrome opened an independent OMP terminal with the current session model");

    const row = await saved.row();
    const [workspace] = (await (await local("/v1/workspaces")).json()).filter(item => item.id === row.workspace_id);
    const replacement = join(scratch, "replacement-" + randomUUID());
    await mkdir(replacement);
    await waitFor(async () => (await saved.events()).status === "idle", "reattached engine settlement");
    const detached = await local(`/v1/sessions/${row.id}/detach`, "POST", {});
    assert.equal(detached.status, 200, await detached.clone().text());
    const expectHistory = async (status, option) => {
      await page.locator("#session-root-status").getByText(status).waitFor();
      if (await page.locator("#navigation-toggle").getAttribute("aria-expanded") === "false") {
        await tap(page.locator("#navigation-toggle"));
      }
      await tap(page.locator("#refresh"));
      await page.locator("#root option:checked").getByText(option).waitFor({state: "attached"});
      assert.equal(await page.locator("#root").inputValue(), row.root_id);
      assert(await page.locator("#composer").isHidden());
      if (await page.locator("#session-history").getAttribute("open") === null) {
        await tap(page.locator("#session-history summary"));
      }
      const [loaded] = await Promise.all([
        page.waitForResponse(response => response.url().endsWith(`/sessions/${row.id}/saved-history`)),
        tap(page.getByRole("button", {name: "Load saved transcript", exact: true})),
      ]);
      assert.equal(loaded.status(), 200);
      await page.locator("#history-transcript").getByText("Synthetic answer received.", {exact: true}).waitFor();
      assert.equal((await saved.events()).attached, false);
    };
    const newRoot = {path: replacement, environment: "windows"};
    const relocated = await local(`/v1/workspaces/${workspace.id}`, "PATCH", {
      expected: workspace.revision, roots: [{id: row.root_id, ...newRoot}],
    });
    assert.equal(relocated.status, 200, await relocated.clone().text());
    await expectHistory(/original checkout/, /Original root/);
    assert(await page.getByRole("button", {name: "Open registered checkout"}).isVisible());
    console.log("PASS Android Chrome kept the original session target after relocating its registered root");
    const edited = await local(`/v1/workspaces/${workspace.id}`, "PATCH", {
      expected: (await relocated.json()).revision, roots: [newRoot],
    });
    assert.equal(edited.status, 200, await edited.clone().text());
    await expectHistory(/execution root was removed/, /Removed root/);
    console.log("PASS Android Chrome kept the removed root selected and read the original OMP transcript");
  } finally {
    if (device) await local("/v1/remote/devices/" + device.id, "DELETE");
    await devtools.detach();
    await browser.close();
  }
}

main().catch(error => {
  console.error(String(error.message).replace(/#pair=[^\s"'<>]+/g, "#pair=[redacted]"));
  process.exitCode = 1;
});
