const assert = require("node:assert/strict");
const {readFile} = require("node:fs/promises");
const {join} = require("node:path");
const {chromium} = require("playwright");

async function main() {
  const [scratch, port] = process.argv.slice(2);
  assert(scratch && /^\d+$/.test(port || ""), "Pass the running LAN fixture directory and forwarded Chrome debug port.");
  const fixture = JSON.parse(await readFile(join(scratch, "ready.json"), "utf8"));
  const host = JSON.parse(await readFile(join(scratch, "gui", "host.json"), "utf8"));
  assert(Number.isInteger(fixture.model_port), "Start the LAN fixture with the current harness.");
  const name = "Synthetic Android Admin";
  const scopes = ["view", "admin", "terminal"];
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
    assert.match((await document.securityDetails()).issuer, /OMP disposable LAN acceptance CA/);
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

    await tap(page.getByRole("button", {name: "Providers", exact: true}));
    const form = page.locator("#provider-form");
    await form.waitFor();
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

    await tap(page.getByRole("button", {name: "Terminal", exact: true}));
    const [resize] = await Promise.all([
      page.waitForResponse(res => res.url().endsWith("/resize") && res.request().method() === "POST"),
      tap(page.getByRole("button", {name: "Open terminal", exact: true})),
    ]);
    assert.equal(resize.status(), 200);
    const input = page.getByRole("textbox", {name: "Terminal line"});
    const send = async text => {
      await input.fill(text);
      await input.blur();
      await tap(page.getByRole("button", {name: "Send line", exact: true}));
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
