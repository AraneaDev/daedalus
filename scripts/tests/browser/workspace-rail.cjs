const assert = require("node:assert/strict");
const { join } = require("node:path");
const { test } = require("node:test");
const { poll, spawnedPane, start, userWorkspace, uuid } = require("./fixture.cjs");

test("desktop workspace tools show labels and stay reachable when the rail scrolls", async (t) => {
  const { page, state } = await start(t, userWorkspace, (page) => page.setViewportSize({ width: 900, height: 720 }),
    { ignoreDefaultArgs: ["--hide-scrollbars"] });
  const rail = page.locator("#workspace-rail");
  await rail.locator("#add-terminal").waitFor();
  const tools = rail.getByRole("group", { name: "Workspace tools" });
  const refresh = tools.getByRole("button", { name: "Refresh" });
  assert.deepEqual(await tools.locator("button").allInnerTexts(), ["Add terminal", "Activity", "Refresh"]);
  assert.equal(await rail.locator("#open-sharing").innerText(), "Sharing");
  assert(await page.locator("#workspace-branch").evaluate((node) =>
    getComputedStyle(node, "::before").maskImage.includes("/workbench-icons/branch.svg")));
  assert(await tools.evaluate((node) => {
    const buttons = [...node.querySelectorAll("button")];
    return node.getBoundingClientRect().bottom === node.parentElement.getBoundingClientRect().bottom &&
      buttons.every((button) => button.offsetTop === buttons[0].offsetTop && button.scrollWidth <= button.clientWidth);
  }));
  state.workspaces = [userWorkspace, ...Array.from({ length: 12 }, (_, i) =>
    ({ ...userWorkspace, id: crypto.randomUUID(), name: "Project " + i, panes: [] }))];
  await page.evaluate(() => refreshWorkspace(true));
  assert(await rail.evaluate((node) => node.scrollHeight > node.clientHeight && node.scrollWidth <= node.clientWidth));
  await tools.getByRole("button", { name: "Activity" }).focus();
  await page.keyboard.press("Tab");
  assert(await refresh.evaluate((node) => node === document.activeElement && node.matches(":focus-visible") &&
    getComputedStyle(node).boxShadow.includes("0px -2px") &&
    node.getBoundingClientRect().bottom <= document.getElementById("workspace-rail").getBoundingClientRect().bottom));
});

test("duplicate rail cards show their distinct locations and keep restored focus in view", async (t) => {
  const branch = "feature-" + "long".repeat(26);
  const primary = { ...userWorkspace, name: "API", root_dir: "/fixture/frontend/api", git_branch: branch,
    panes: [userWorkspace.panes[0], { ...userWorkspace.panes[1], last_exit_code: 3, has_failure_trace: true }] };
  const sibling = { ...primary, id: "ab123456-0000-4000-8000-100000000001", root_dir: "/fixture/backend/api", panes: [] };
  const same = { ...sibling, id: "ac123456-0000-4000-8000-100000000002" };
  const { page, state } = await start(t, primary, (_, state) => {
    state.workspaces = [primary, sibling, same];
  });
  const rail = page.getByRole("navigation", { name: "Workspaces" });
  const active = page.getByTestId("workspace-" + primary.id);
  const siblingRow = page.getByTestId("workspace-" + sibling.id);
  const sameRow = page.getByTestId("workspace-" + same.id);
  await active.waitFor();
  assert.equal(await active.locator(".workspace-row-location").textContent(), "frontend/api");
  assert.equal(await siblingRow.locator(".workspace-row-location").textContent(), "#ab123456");
  assert.equal(await sameRow.locator(".workspace-row-location").textContent(), "#ac123456");
  assert.equal(await sameRow.getAttribute("aria-label"), "API · /fixture/backend/api · " + same.id);
  assert(await active.evaluate((node) => {
    const branch = node.querySelector(".workspace-row-branch > span");
    const action = node.parentElement.querySelector(".workspace-row-result");
    return branch.getBoundingClientRect().right <= action.getBoundingClientRect().left;
  }));
  assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));

  await active.focus();
  state.workspaces.unshift(...Array.from({ length: 8 }, (_, index) => ({
    ...primary, id: "ee000000-0000-4000-8000-" + (index + 1).toString().padStart(12, "0"),
    name: "Checkout " + index, panes: [],
  })));
  await page.evaluate(() => refreshWorkspace(true));
  await page.waitForFunction((node) => {
    const rail = document.getElementById("workspace-rail");
    const visible = rail.getBoundingClientRect();
    const row = node.getBoundingClientRect();
    return node === document.activeElement && row.top >= visible.top && row.bottom <= visible.bottom;
  }, await active.elementHandle());
  assert(await rail.evaluate((node) => node.scrollTop > 0));
});

test("desktop browser workspace rail scrolls independently of the active terminal", async (t) => {
  const active = { ...userWorkspace, name: "Release workspace" };
  const { page } = await start(t, active, (_, state) => {
    state.workspaces = [active, ...Array.from({ length: 14 }, (_, index) => {
      const suffix = String(index + 1).padStart(2, "0");
      return { ...active, id: "14760000-0000-4000-8000-0000000000" + suffix,
        name: "Rail workspace " + suffix, root_dir: "/fixture/rail-" + suffix,
        project: { repository: null, tools: [] }, slot_index: index + 3, git_branch: null, panes: [] };
    })];
  }, { deviceScaleFactor: 1.5, ignoreDefaultArgs: ["--hide-scrollbars"] });
  await page.setViewportSize({ width: 960, height: 600 });
  await page.emulateMedia({ colorScheme: "dark" });
  const rail = page.getByRole("navigation", { name: "Workspaces", exact: true });
  const terminal = page.locator("#terminal-viewport");
  await terminal.waitFor();
  const pane = await page.locator("#pane-id").textContent();
  const bounds = await rail.boundingBox();
  await page.mouse.move(bounds.x + bounds.width / 2, bounds.y + 24);
  await page.mouse.wheel(0, 29);
  await page.waitForFunction(() => document.getElementById("workspace-rail").scrollTop > 0);
  const captures = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  if (captures) await page.screenshot({ path: join(captures, "browser-workspace-rail-scrollbar-partial.png") });
  await page.mouse.wheel(0, 5000);
  await page.waitForFunction(() => {
    const rail = document.getElementById("workspace-rail");
    return rail.scrollTop > 0 && Math.abs(rail.scrollHeight - rail.clientHeight - rail.scrollTop) <= 1;
  });
  assert.equal(await page.locator("#pane-id").textContent(), pane);
  assert(await page.getByRole("heading", { name: active.name, exact: true }).isVisible());
  if (captures) await page.screenshot({ path: join(captures, "browser-workspace-rail-scrollbar.png") });
});

test("workspace rail exposes Docker health without overlapping phone actions", async (t) => {
  const healthy = { name: "api", service: "api", state: "Running", health: "healthy", ports: [8080] };
  const degraded = { name: "worker", service: "worker", state: "running", health: "unhealthy", ports: [] };
  const first = {
    ...userWorkspace, containers: [healthy, degraded],
    panes: [userWorkspace.panes[0], { ...userWorkspace.panes[1], last_exit_code: 3, has_failure_trace: true }],
  };
  const second = { ...userWorkspace, id: spawnedPane, name: "Without containers" };
  const { page, state } = await start(t, first, (_page, state) => {
    state.workspaces = [first, second];
  });
  const rail = page.getByRole("navigation", { name: "Workspaces" });
  const workspace = rail.getByRole("button", { name: first.name, exact: true });
  const row = workspace.locator("..");
  const badge = row.getByText("1/2 up !", { exact: true });
  await badge.waitFor();
  assert.equal(await badge.getAttribute("data-tone"), "danger");
  assert.equal(await rail.getByRole("button", { name: second.name, exact: true })
    .locator("..").locator(".workspace-docker-badge:visible").count(), 0);
  assert(await workspace.evaluate((node) => node.getAttribute("aria-describedby").split(" ")
    .some((id) => document.getElementById(id)?.textContent === "Docker: 1 of 2 containers up")));
  const fail = row.getByRole("button", { name: "Failed · Inspect runner failure in " + first.name });
  const [badgeBounds, failBounds] = await Promise.all([badge.boundingBox(), fail.boundingBox()]);
  assert(badgeBounds.x + badgeBounds.width <= failBounds.x || badgeBounds.y >= failBounds.y + failBounds.height);
  await fail.focus();
  const anchor = await fail.elementHandle();
  state.workspaces[0] = { ...first, containers: [healthy, { ...degraded, health: null }] };
  await page.evaluate(() => refreshWorkspace(true));
  const good = row.getByText("2/2 up", { exact: true });
  await good.waitFor();
  assert.equal(await good.getAttribute("data-tone"), "success");
  assert(await anchor.evaluate((node) => node.isConnected && node === document.activeElement));
  state.workspaces[0] = { ...first, containers: [] };
  await page.evaluate(() => refreshWorkspace(true));
  await good.waitFor({ state: "hidden" });
  assert(await anchor.evaluate((node) => node.isConnected && node === document.activeElement));
});

test("workspace explorer groups repositories and keeps row status, actions, and keyboard focus", async (t) => {
  const first = {
    ...userWorkspace, name: "Primary checkout", project: { repository: "/fixture/one/api" },
    git_status: { dirty: true, ahead: 1, behind: 0 },
    bound_ports: [{ host_port: 48001, service: "Health API" }, { host_port: 48001 }],
    panes: [
      userWorkspace.panes[0],
      { ...userWorkspace.panes[1], last_exit_code: 3, has_failure_trace: true },
      { ...userWorkspace.panes[1], id: spawnedPane, last_exit_code: 0, has_failure_trace: true },
    ],
  };
  const second = {
    ...first, id: "c3891420-c291-4086-a966-135f209cfac1", name: "Second checkout",
    root_dir: "/fixture/two/api", project: { repository: "/fixture/two/api" }, panes: [], bound_ports: [],
  };
  const loose = {
    ...second, id: "a1ee7776-ccde-4e3e-ae3d-c6138f071bd7", name: "Loose folder",
    root_dir: "/fixture/loose", project: {}, git_branch: null, git_status: null,
  };
  const { page, state } = await start(t, first, (_page, state) => {
    state.workspaces = [first, second, loose];
  });
  const rail = page.getByRole("navigation", { name: "Workspaces" });
  const primary = rail.getByRole("button", { name: "Primary checkout", exact: true });
  await primary.waitFor();
  assert.deepEqual(await rail.locator(".workspace-repository").allTextContents(), ["one/api", "two/api", "Other workspaces"]);
  assert(await primary.getByText("main * ↑1", { exact: true }).isVisible());
  assert(await primary.getByText("Idle · 1 port", { exact: true }).isVisible());
  await rail.getByText("Health API · bound :48001", { exact: true }).waitFor();
  const mask = await primary.locator(".workspace-row-name").evaluate((node) => getComputedStyle(node, "::before").maskImage);
  assert(mask.includes("/workbench-icons/folder.svg"));
  const close = rail.getByRole("button", { name: "Close Second checkout", exact: true });
  const closeBounds = await close.boundingBox();
  assert(closeBounds.width >= 44 && closeBounds.height >= 44);
  await close.press("Enter");
  const confirm = page.getByRole("dialog", { name: "Close workspace" });
  assert(await confirm.getByText("Second checkout", { exact: true }).isVisible());
  state.workspaces[1] = { ...second, git_branch: "updated" };
  await page.evaluate(() => refreshWorkspace(true));
  assert(await page.locator("#workspaces").getByText("updated * ↑1", { exact: true }).isVisible());
  await page.keyboard.press("Escape");
  await confirm.waitFor({ state: "hidden" });
  await page.waitForFunction((id) => document.activeElement?.dataset.rowAction === "close" &&
    document.activeElement.closest(".workspace-row")?.dataset.workspaceRow === id, second.id);
  assert.equal(await primary.getAttribute("aria-current"), "true");
  assert(await primary.locator("..").getByText("Passed", { exact: true }).isVisible());
  assert(await primary.evaluate((node) =>
    node.getAttribute("aria-describedby").split(" ").some((id) => document.getElementById(id)?.textContent === "Passed")));
  assert.equal(await rail.getByRole("button", { name: "Failed · Inspect runner failure in Primary checkout" }).count(), 0);

  state.workspaces[0] = { ...first, panes: first.panes.slice(0, 2) };
  await page.evaluate(() => refreshWorkspace(true));
  const failed = rail.getByRole("button", { name: "Failed · Inspect runner failure in Primary checkout" });
  const failureStyle = (node) => {
    const style = getComputedStyle(node);
    return [style.color, style.backgroundColor, style.fontWeight, style.borderTopWidth];
  };
  const atRest = await failed.evaluate(failureStyle);
  assert.deepEqual(atRest.slice(1), ["rgba(0, 0, 0, 0)", "400", "0px"]);
  await failed.hover();
  assert.equal((await failed.evaluate(failureStyle))[0], atRest[0]);
  const longName = "Long checkout name that needs space for a runner failure action";
  state.workspaces[0] = { ...first, name: longName, panes: first.panes.slice(0, 2) };
  await page.evaluate(() => refreshWorkspace(true));
  const longRow = rail.getByRole("button", { name: longName, exact: true }).locator("..");
  assert(await longRow.evaluate((row) => {
    const text = row.querySelector(".workspace-row-name > span");
    const action = row.querySelector(".workspace-row-result");
    return text.scrollWidth > text.clientWidth &&
      getComputedStyle(text).textOverflow === "ellipsis" &&
      text.getBoundingClientRect().right < action.getBoundingClientRect().left;
  }));
  state.workspaces[0] = first;
  await page.evaluate(() => refreshWorkspace(true));
  await primary.locator("..").getByText("Passed", { exact: true }).waitFor();

  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const toggle = page.getByRole("button", { name: "Workspaces", exact: true });
  if (await toggle.getAttribute("aria-expanded") === "false") await toggle.click();
  const choices = rail.locator(".workspace-row-name > span");
  assert.deepEqual(await choices.allTextContents(), ["Primary checkout", "Second checkout", "Loose folder"]);
  await page.locator("#workspace-views").getByRole("button", { name: "Terminals", exact: true }).click();

  await primary.focus();
  state.workspaces[0] = { ...first, git_status: { ...first.git_status, ahead: 2 } };
  await page.evaluate(() => refreshWorkspace(true));
  assert(await primary.evaluate((node) => node === document.activeElement));
  assert(await rail.getByText("main * ↑2", { exact: true }).isVisible());
  await primary.press("ArrowDown");
  const next = rail.getByRole("button", { name: "Second checkout", exact: true });
  await page.getByRole("heading", { name: "Second checkout", exact: true }).waitFor();
  assert(await next.evaluate((node) => node === document.activeElement));
  assert.equal(await next.getAttribute("aria-current"), "true");
  assert(await rail.getByText("No service observations", { exact: true }).isVisible());
  assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));

  state.workspaces[1] = { ...second, name: first.name };
  await page.evaluate(() => refreshWorkspace(true));
  await rail.getByRole("button", { name: "Close Primary checkout · /fixture/two/api", exact: true }).press("Enter");
  assert(await confirm.getByText("Primary checkout · /fixture/two/api", { exact: true }).isVisible());
  state.workspaces.splice(1, 1);
  await page.evaluate(() => refreshWorkspace(true));
  await page.keyboard.press("Escape");
  await confirm.waitFor({ state: "hidden" });
  await page.waitForFunction((id) => document.activeElement?.dataset.id === id, first.id);
});

test("the rail shows inactive workspace checks and updates them without replacing focused controls", async (t) => {
  const manifest = { sidebar_widgets: [{ title: "Checks", provider: "ci", statuses: ["build", "lint"] }] };
  const second = {
    ...userWorkspace, id: "77777777-7777-4777-8777-777777777777", name: "API checkout",
    root_dir: "/fixture/api", panes: [], manifest,
    project: { ...userWorkspace.project, tools: ["Cargo", "Node.js"] },
    external_statuses: [{ source: "ci.build", label: "Passed", level: "ok", detail: "12 tests" }],
  };
  const { page, state } = await start(t, userWorkspace, (_, state) => {
    state.workspaces = [userWorkspace, second];
  });
  const rail = page.getByRole("navigation", { name: "Workspaces" });
  const reports = rail.getByRole("list", { name: "Status details for API checkout" });
  await reports.getByText("Cargo · Node.js", { exact: true }).waitFor();
  assert(await reports.getByText("OK · build · Passed", { exact: true }).isVisible());
  assert(await reports.getByText("lint · No report", { exact: true }).isVisible());
  assert.equal(await reports.getByRole("button").count(), 0);
  assert(await reports.evaluate((list, id) => list.previousElementSibling?.dataset.workspaceRow === id, second.id));
  const close = rail.getByRole("button", { name: "Close API checkout", exact: true });
  const secondCard = rail.getByTestId("workspace-" + second.id);
  const publisher = secondCard.locator(".workspace-publisher-badge");
  await publisher.filter({ hasText: "Passed" }).waitFor();
  assert.equal(await publisher.evaluate((node) => getComputedStyle(node).borderTopWidth), "0px");
  assert.equal(await publisher.evaluate((node) => getComputedStyle(node).fontWeight), "400");
  assert.equal(await publisher.evaluate((node) => getComputedStyle(node).textAlign), "center");
  await close.focus();
  const control = await close.elementHandle();
  state.workspaces[1] = {
    ...second, external_statuses: [{ source: "ci.build", label: "Needs review", level: "warn", detail: "Two warnings" }],
  };
  await page.evaluate(() => refreshWorkspace(true));
  await reports.getByText("Warning · build · Needs review", { exact: true }).waitFor();
  await publisher.filter({ hasText: "Needs review" }).waitFor();
  assert(await control.evaluate((node) => node.isConnected && document.activeElement === node));
  assert.equal(await reports.getByText("OK · build · Passed", { exact: true }).count(), 0);
  assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
  assert.equal(await secondCard.locator(".workspace-publisher-detail").textContent(), "");
  await secondCard.press("Enter");
  await page.getByRole("heading", { name: second.name, exact: true }).waitFor();
  const workspaces = page.getByRole("button", { name: "Workspaces", exact: true });
  if (await workspaces.getAttribute("aria-expanded") === "false") await workspaces.click();
  await secondCard.getByText("[CI.] Two warnings", { exact: true }).waitFor();
  const description = await secondCard.evaluate((button) => button.getAttribute("aria-describedby")
    .split(" ").map((id) => document.getElementById(id)?.textContent).join(" "));
  assert.match(description, /ci\.build · Warning · Needs review · ci\.build · Two warnings/);
});

test("the rail exposes Sharing and reports detected tools and manifest statuses", async (t) => {
  const { page } = await start(t, {
    ...userWorkspace,
    project: { ...userWorkspace.project, tools: ["Cargo", "Node.js"] },
    manifest: { sidebar_widgets: [{ title: "Checks", provider: "ci", statuses: ["build", "lint"] }] },
    external_statuses: [{ source: "ci.build", label: "Passed", level: "ok", detail: "12 tests" }],
  });
  await page.setViewportSize({ width: 1440, height: 900 });
  const rail = page.getByRole("navigation", { name: "Workspaces" });
  const sharing = rail.getByRole("button", { name: "Sharing", exact: true });
  assert.equal(await sharing.getAttribute("data-icon"), "sharing");
  assert.equal((await rail.getByRole("button", { name: "New workspace" }).boundingBox()).height, 29);
  assert.equal((await sharing.boundingBox()).height, 29);
  assert.equal((await sharing.boundingBox()).y, (await rail.getByRole("button", { name: "New Git worktree" }).boundingBox()).y);
  assert((await sharing.boundingBox()).y < (await rail.getByRole("heading", { name: "Workspace services" }).boundingBox()).y);
  const details = rail.getByText("Workspace details", { exact: true });
  await details.click();
  const workspaceInfo = rail.locator("#workspace-info");
  await workspaceInfo.getByText("Cargo · Node.js", { exact: true }).waitFor();
  assert(await workspaceInfo.getByText("Checks", { exact: true }).isVisible());
  assert(await workspaceInfo.getByText("OK · build · Passed · 12 tests", { exact: true }).isVisible());
  assert(await workspaceInfo.getByText("lint · No report", { exact: true }).isVisible());
  await page.setViewportSize({ width: 320, height: 720 });
  const shareTarget = await sharing.boundingBox();
  assert(shareTarget.width >= 44 && shareTarget.height >= 44);
  assert((await details.boundingBox()).height >= 44);
  await sharing.press("Enter");
  await page.getByRole("heading", { name: "Workspace sharing", exact: true }).waitFor();
  assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
  await page.getByRole("dialog", { name: "Workspace settings" }).getByRole("button", { name: "Close", exact: true }).press("Enter");
  await page.getByRole("button", { name: "Launch and workspace actions" }).press("Enter");
  const menu = page.getByRole("dialog", { name: "Workspace actions" });
  await menu.getByRole("button", { name: "Sharing", exact: true }).press("Enter");
  await page.getByRole("heading", { name: "Workspace sharing", exact: true }).waitFor();
  assert.equal(await page.locator("#workspace-menu").evaluate((dialog) => dialog.open), false);
});

test("the top toolbar keeps workspace views and touch controls reachable with long names", async (t) => {
  const { page, state } = await start(t, userWorkspace, undefined, { hasTouch: true, ignoreDefaultArgs: ["--hide-scrollbars"] });
  const toolbar = page.locator(".topbar");
  const title = toolbar.locator("#workspace-name");
  const board = toolbar.getByRole("button", { name: "Agent Board", exact: true });
  await board.waitFor();
  const workspaceLabel = "Team services and release verification for a shared workspace";
  const branchLabel = "feature/desktop-and-browser-workspace-parity-validation";
  for (const viewport of [{ width: 320, height: 262 }, { width: 640, height: 300 }, { width: 1440, height: 900 }]) {
    await page.setViewportSize(viewport);
    for (const workspace of [userWorkspace, { ...userWorkspace, name: workspaceLabel, git_branch: branchLabel }]) {
      state.workspace = workspace;
      await page.evaluate(() => refreshWorkspace(true));
      await title.getByText(workspace.name, { exact: true }).waitFor();
      assert(await toolbar.evaluate((node) => {
        const bar = node.getBoundingClientRect();
        const controls = [...node.querySelectorAll(".workbench-utilities button")]
          .filter((button) => button.getClientRects().length > 0);
        const views = node.querySelector("#workspace-views");
        const tabBounds = views.getBoundingClientRect();
        const actionBounds = node.querySelector(".workbench-utilities").getBoundingClientRect();
        const workspace = node.querySelector("#workspace-name").getBoundingClientRect();
        const compact = innerWidth <= 520;
        return bar.height <= (compact ? 100 : 50) && node.scrollWidth <= node.clientWidth &&
          workspace.width >= 32 && controls.length === 4 && views.querySelectorAll("button").length === 2 &&
          (compact ? tabBounds.top >= actionBounds.bottom : Math.abs(tabBounds.top - actionBounds.top) < 2) &&
          [...controls, ...views.querySelectorAll("button")].every((button) => {
            const rect = button.getBoundingClientRect();
            return rect.width >= 44 && rect.height >= 44 && rect.top >= bar.top && rect.bottom <= bar.bottom;
          });
      }), `reachable toolbar controls at ${viewport.width}px for ${workspace.name}`);
    }
  }
  await page.setViewportSize({ width: 320, height: 262 });
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  if (capture) await toolbar.screenshot({ path: join(capture, "browser-compact-toolbar.png") });
  await board.click();
  await page.getByRole("heading", { name: "Agent Board", exact: true }).waitFor();
});

test("workspace chrome offers branch context, a collapsible rail and local Focus/Split", async (t) => {
  const { page, calls } = await start(t);
  await page.setViewportSize({ width: 1440, height: 900 });
  const rail = page.getByRole("navigation", { name: "Workspaces" });
  const toggle = page.getByRole("button", { name: "Workspaces", exact: true });
  await rail.getByText("main", { exact: true }).waitFor();
  await page.getByRole("button", { name: "Split terminals", exact: true }).waitFor();
  const chrome = await page.locator(".topbar").evaluate((node) => {
    const header = node.getBoundingClientRect();
    const layout = document.querySelector(".layout").getBoundingClientRect();
    const name = document.getElementById("workspace-name").getBoundingClientRect();
    const branch = document.getElementById("workspace-branch").getBoundingClientRect();
    const buttonSizes = [...node.querySelectorAll(".workbench-utilities button")].map((button) => {
      const { width, height } = button.getBoundingClientRect();
      return [width, height];
    });
    return [header.height, layout.top, branch.top === name.top, buttonSizes];
  });
  assert.deepEqual(chrome, [40, 40, true, [[32, 29], [32, 29], [32, 29], [32, 29]]]);
  const railFrame = rail.locator("..");
  assert.equal((await railFrame.boundingBox()).width, 300);
  const focusRail = await railFrame.boundingBox();
  assert.equal((await page.locator(".rail-header").boundingBox()).height, 32);
  assert.equal((await toggle.locator("span").boundingBox()).x - focusRail.x, 26);
  assert.equal(await toggle.getAttribute("title"), "Workspaces");
  for (const [name, icon] of [["Add terminal", "add"], ["Sharing", "sharing"], ["Activity", "activity"], ["Refresh", "refresh"]]) {
    const control = rail.getByRole("button", { name, exact: true });
    assert.equal((await control.boundingBox()).height, 29);
    assert(await control.evaluate((node, icon) =>
      getComputedStyle(node, "::before").maskImage.includes("/workbench-icons/" + icon + ".svg"), icon));
  }
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  if (capture) {
    await page.emulateMedia({ colorScheme: "dark" });
    await page.setViewportSize({ width: 900, height: 720 });
    await page.screenshot({ path: join(capture, "browser-workspace-chrome.png") });
    await page.setViewportSize({ width: 1440, height: 900 });
  }
  await rail.getByText("Workspace details", { exact: true }).click();
  assert(await rail.getByText("Folder · /fixture/project", { exact: true }).isVisible());
  assert.equal(await toggle.getAttribute("aria-expanded"), "true");
  await toggle.press("Enter");
  await rail.waitFor({ state: "hidden" });
  assert.equal(await toggle.getAttribute("aria-expanded"), "false");
  assert(await toggle.evaluate((node) => node === document.activeElement));
  await page.setViewportSize({ width: 320, height: 720 });
  assert.equal(await toggle.innerText(), "Workspaces");
  await toggle.press("Space");
  await rail.waitFor();
  await page.setViewportSize({ width: 1440, height: 900 });

  const divider = page.getByRole("separator", { name: "Terminal column width" });
  const tabs = page.getByRole("navigation", { name: "Terminals" });
  await tabs.getByRole("button", { name: "Runner", exact: true }).click();
  await page.getByRole("button", { name: "Split terminals", exact: true }).click();
  await divider.waitFor();
  await page.getByRole("complementary", { name: "Other terminals" }).waitFor();
  const splitRail = await railFrame.boundingBox();
  assert.deepEqual([splitRail.x, splitRail.width], [0, focusRail.width]);
  await page.getByRole("button", { name: "Focus terminal", exact: true }).click();
  await divider.waitFor({ state: "hidden" });
  assert.equal((await railFrame.boundingBox()).x, 0);
  assert.equal(await tabs.getByRole("button", { name: "Runner", exact: true }).getAttribute("aria-current"), "true");
  assert(!calls.some(({ request }) => request.action === "settings.update"));

  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Workspace settings" });
  await settings.getByLabel("Split terminal view").check();
  await settings.getByRole("button", { name: "Save shared settings" }).click();
  await settings.getByText("Shared settings saved.").waitFor();
  await settings.getByRole("button", { name: "Close", exact: true }).click();
  await divider.waitFor();

  await rail.getByRole("button", { name: "Worktree", exact: false }).click();
  await page.getByRole("dialog", { name: "New Git Worktree", exact: true }).waitFor();
  await page.keyboard.press("Escape");
  await rail.getByRole("button", { name: "Worktree", exact: false }).waitFor();
  await page.setViewportSize({ width: 781, height: 440 });
  await divider.waitFor({ state: "hidden" });
  await page.getByRole("button", { name: "Find", exact: true }).click();
  await page.getByLabel("Find terminal text").waitFor();
  assert(await page.evaluate(() => document.documentElement.scrollHeight === innerHeight));
  await page.setViewportSize({ width: 320, height: 720 });
  assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
});

test("stopping a workspace keeps its rail card marked stopped until Start brings it back", async (t) => {
  const { page, calls } = await start(t);
  const palette = page.getByTestId("command-palette");
  const powerCommands = async () => {
    await page.getByTestId("open-commands").click();
    await palette.waitFor();
    const labels = await palette.locator("[data-command]").evaluateAll((rows) => rows.map((row) => row.dataset.command));
    return labels.filter((label) => label === "Stop workspace" || label === "Start workspace");
  };
  const card = page.getByTestId("workspace-" + userWorkspace.id);
  await card.waitFor();
  assert.deepEqual(await powerCommands(), ["Stop workspace"]);
  const stopRow = palette.getByRole("button", { name: "Stop workspace", exact: true });
  assert.match(await stopRow.getAttribute("aria-description"), /after confirmation/);
  await stopRow.click();
  const confirmation = page.getByRole("dialog", { name: "Stop Fixture project?", exact: true });
  await confirmation.waitFor();
  assert.equal(await confirmation.getAttribute("aria-describedby") !== null, true);
  await confirmation.getByText("This stops 2 running terminals. Stop deletes recovery entries and saved history.", { exact: true }).waitFor();
  assert(await confirmation.getByRole("button", { name: "Cancel", exact: true })
    .evaluate((node) => node === document.activeElement), "Cancel is the default");
  await page.keyboard.press("Escape");
  await confirmation.waitFor({ state: "hidden" });
  assert.equal(calls.some(({ request }) => request.action === "workspace.stop"), false);

  assert.deepEqual(await powerCommands(), ["Stop workspace"]);
  await stopRow.click();
  await confirmation.getByRole("button", { name: "Stop workspace", exact: true }).click();
  await poll(() => calls.some(({ request }) => request.action === "workspace.stop"));
  await confirmation.waitFor({ state: "hidden" });
  const stop = calls.find(({ request }) => request.action === "workspace.stop");
  assert.equal(stop.request.workspace_id, userWorkspace.id);
  assert.match(stop.request_id, uuid);
  await card.getByText("Stopped", { exact: true }).waitFor();

  assert.deepEqual(await powerCommands(), ["Start workspace"]);
  await palette.getByRole("button", { name: "Start workspace", exact: true }).click();
  await poll(() => calls.some(({ request }) => request.action === "workspace.start"));
  const startCall = calls.find(({ request }) => request.action === "workspace.start");
  assert.equal(startCall.request.workspace_id, userWorkspace.id);
  assert.equal(startCall.request.options.launch_project_commands, true, "Start launches the saved setup");
  await card.getByText("Stopped", { exact: true }).waitFor({ state: "detached" });
  assert.deepEqual(await powerCommands(), ["Stop workspace"]);
});

test("a workspace whose terminals all exited offers Start workspace", async (t) => {
  const exited = { ...userWorkspace, default_panes_pending: false,
    panes: userWorkspace.panes.map((pane) => ({ ...pane, status: { exited: { code: 0 } } })) };
  const { page, calls } = await start(t, exited);
  const palette = page.getByTestId("command-palette");
  await page.getByTestId("workspace-" + exited.id).waitFor();
  await page.getByTestId("open-commands").click();
  await palette.waitFor();
  const labels = await palette.locator("[data-command]").evaluateAll((rows) => rows.map((row) => row.dataset.command));
  assert(labels.includes("Start workspace"), labels.join(", "));
  assert(!labels.includes("Stop workspace"), labels.join(", "));
  await palette.getByRole("button", { name: "Start workspace", exact: true }).click();
  await poll(() => calls.some(({ request }) => request.action === "workspace.start"));
});

test("moving a project reorders the rail through the daemon and stops at the edges", async (t) => {
  const first = { ...userWorkspace, name: "First project", project: { repository: "/fixture/first", tools: [] } };
  const second = {
    ...userWorkspace, id: "5e000000-0000-4000-8000-000000000002", name: "Second project", root_dir: "/fixture/second",
    project: { repository: "/fixture/second", tools: [] }, slot_index: 1, panes: [],
  };
  const loose = {
    ...userWorkspace, id: "5e000000-0000-4000-8000-000000000003", name: "Loose folder", root_dir: "/fixture/loose",
    project: { repository: null, tools: [] }, slot_index: 2, git_branch: null, panes: [],
  };
  const { page, calls } = await start(t, first, (_, state) => {
    state.workspaces = [first, second, loose];
  });
  const palette = page.getByTestId("command-palette");
  const moveCommands = async () => {
    await page.getByTestId("open-commands").click();
    await palette.waitFor();
    const labels = await palette.locator("[data-command]").evaluateAll((rows) => rows.map((row) => row.dataset.command));
    return labels.filter((label) => label.startsWith("Move project"));
  };
  const rowTop = async (workspace) => (await page.getByTestId("workspace-" + workspace.id).boundingBox()).y;
  await page.getByTestId("workspace-" + first.id).waitFor();
  assert(await rowTop(first) < await rowTop(second));

  assert.deepEqual(await moveCommands(), ["Move project down"]);
  await palette.getByRole("button", { name: "Move project down", exact: true }).click();
  await poll(() => calls.some(({ request }) => request.action === "workspace.set_project_order"));
  const call = calls.find(({ request }) => request.action === "workspace.set_project_order");
  assert.deepEqual(call.request.repositories, ["/fixture/second", "/fixture/first"]);
  assert.match(call.request_id, uuid);
  await page.waitForFunction(([top, bottom]) => {
    const y = (id) => document.querySelector('[data-testid="workspace-' + id + '"]')?.getBoundingClientRect().y;
    return y(top) < y(bottom);
  }, [second.id, first.id]);

  assert.deepEqual(await moveCommands(), ["Move project up"]);
  await page.keyboard.press("Escape");
  await page.getByTestId("workspace-" + loose.id).click();
  await page.waitForFunction((name) => document.getElementById("workspace-name")?.textContent === name, loose.name);
  assert.deepEqual(await moveCommands(), []);
});

test("a workspace with running containers but no terminals can still stop", async (t) => {
  const container = (name, state) => ({ name, service: name, state, health: null, ports: [] });
  const hotel = {
    ...userWorkspace, panes: [], default_panes_pending: false, compose_project_name: "application-hotel",
    containers: [container("db", "running"), container("app", "exited")],
  };
  const { page, calls } = await start(t, hotel);
  const palette = page.getByTestId("command-palette");
  await page.getByTestId("workspace-" + hotel.id).waitFor();
  await page.getByTestId("open-commands").click();
  await palette.waitFor();
  await palette.getByRole("button", { name: "Stop workspace", exact: true }).click();
  const confirmation = page.getByRole("dialog", { name: "Stop Fixture project?", exact: true });
  await confirmation.getByText("This runs docker compose stop for 1 running container. "
    + "Containers and volumes are kept. Stop deletes recovery entries and saved history.", { exact: true }).waitFor();
  await confirmation.getByRole("button", { name: "Stop workspace", exact: true }).click();
  await poll(() => calls.some(({ request }) => request.action === "workspace.stop"));
});

test("workspace ordering stays local to the repository and viewer", async (t) => {
  const primary = { ...userWorkspace, project: { repository: "/work/api" } };
  const sibling = { ...primary, name: "Sibling", id: "ab123456-0000-4000-8000-100000000001", panes: [] };
  const other = { ...sibling, name: "Other", id: "ac123456-0000-4000-8000-100000000002", project: { repository: "/work/b" } };
  const { page, state } = await start(t, primary, (_, state) => { state.workspaces = [primary, sibling, other]; });
  await page.setViewportSize({ width: 1440, height: 980 });
  const rows = page.locator("#workspaces .workspace-row-open");
  const order = () => rows.evaluateAll((items) => items.map((item) => item.dataset.id));
  await rows.first().press("Alt+Shift+ArrowDown");
  assert.deepEqual(await order(), [sibling.id, primary.id, other.id]);
  await page.reload();
  await rows.nth(2).waitFor();
  await page.locator("#terminal-area").waitFor();
  await page.evaluate(() => document.fonts.ready);
  await rows.first().dragTo(rows.nth(2));
  assert.deepEqual(await order(), [sibling.id, primary.id, other.id]);
  await rows.nth(1).dragTo(rows.first(), { targetPosition: { x: 55, y: 14 } });
  assert.deepEqual(await order(), [primary.id, sibling.id, other.id]);
  assert.deepEqual(state.workspaces.map(({ id }) => id), [primary.id, sibling.id, other.id]);
});
