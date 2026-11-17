import { expect, test } from "@playwright/test";

test("log in, manage files, log out", async ({ page }) => {
  await page.goto("/");

  // Sign in.
  await page.getByLabel("Username").fill("admin");
  await page.getByLabel("Password").fill("e2e-password");
  await page.getByRole("button", { name: "Sign in", exact: true }).click();
  await expect(page).toHaveURL(/\/drive\/home$/);
  await expect(page.getByText("This folder is empty.")).toBeVisible();

  // Create a folder and open it.
  await page.getByRole("button", { name: "New folder" }).click();
  await page.getByLabel("Folder name").fill("Photos");
  await page.getByRole("button", { name: "Create" }).click();
  await page.getByRole("link", { name: "Photos" }).click();
  await expect(page).toHaveURL(/\/drive\/home\/Photos$/);
  await expect(page.getByRole("navigation", { name: "Folder path" })).toContainText("Photos");

  // Upload a file.
  await page.getByTestId("file-input").setInputFiles({
    name: "note.txt",
    mimeType: "text/plain",
    buffer: Buffer.from("hello from e2e"),
  });
  const row = page.getByRole("row", { name: /note\.txt/ });
  await expect(row).toBeVisible();
  await expect(row).toContainText("14 B");

  // Download it and check the bytes.
  const downloadPromise = page.waitForEvent("download");
  await row.hover();
  await row.getByRole("button", { name: "Download" }).click();
  const download = await downloadPromise;
  expect(download.suggestedFilename()).toBe("note.txt");
  const stream = await download.createReadStream();
  const chunks: Buffer[] = [];
  for await (const chunk of stream) chunks.push(chunk as Buffer);
  expect(Buffer.concat(chunks).toString()).toBe("hello from e2e");

  // Rename.
  await row.hover();
  await row.getByRole("button", { name: "Rename" }).click();
  await page.getByLabel("New name").fill("renamed.txt");
  await page.getByRole("button", { name: "Rename" }).last().click();
  await expect(page.getByRole("row", { name: /renamed\.txt/ })).toBeVisible();

  // The session survives a reload.
  await page.reload();
  await expect(page.getByRole("row", { name: /renamed\.txt/ })).toBeVisible();

  // Delete.
  const renamed = page.getByRole("row", { name: /renamed\.txt/ });
  await renamed.hover();
  await renamed.getByRole("button", { name: "Delete" }).click();
  await page.getByRole("dialog").getByRole("button", { name: "Move to trash" }).click();
  await expect(page.getByText("This folder is empty.")).toBeVisible();

  // Shared space.
  await page.getByRole("link", { name: "Shared" }).click();
  await expect(page).toHaveURL(/\/drive\/shared$/);

  // Sign out.
  await page.getByRole("button", { name: "Sign out" }).click();
  await expect(page.getByRole("button", { name: "Sign in", exact: true })).toBeVisible();
});

test("wrong password shows an error", async ({ page }) => {
  await page.goto("/");
  await page.getByLabel("Username").fill("admin");
  await page.getByLabel("Password").fill("not the password");
  await page.getByRole("button", { name: "Sign in", exact: true }).click();
  await expect(page.getByRole("alert")).toHaveText("invalid username or password");
});

test("large files upload resumably", async ({ page }) => {
  await page.goto("/");
  await page.getByLabel("Username").fill("admin");
  await page.getByLabel("Password").fill("e2e-password");
  await page.getByRole("button", { name: "Sign in", exact: true }).click();
  await expect(page).toHaveURL(/\/drive\/home$/);

  // Over the resumable threshold: goes up in tus chunks through the gateway.
  await page.getByTestId("file-input").setInputFiles({
    name: "video.bin",
    mimeType: "application/octet-stream",
    buffer: Buffer.alloc(5 * 1024 * 1024, 7),
  });
  await expect(page.getByRole("list", { name: "Uploads" })).toContainText("Uploaded");
  await expect(page.getByRole("row", { name: /video\.bin/ })).toContainText("5.0 MB");
});

test("trash, restore and share links", async ({ page, browser }) => {
  await page.goto("/");
  await page.getByLabel("Username").fill("admin");
  await page.getByLabel("Password").fill("e2e-password");
  await page.getByRole("button", { name: "Sign in", exact: true }).click();
  await expect(page).toHaveURL(/\/drive\/home$/);

  await page.getByTestId("file-input").setInputFiles({
    name: "keep.txt",
    mimeType: "text/plain",
    buffer: Buffer.from("keep me"),
  });
  const row = page.getByRole("row", { name: /keep\.txt/ });
  await expect(row).toBeVisible();

  // Delete moves it to the trash; restore brings it back.
  await row.hover();
  await row.getByRole("button", { name: "Delete" }).click();
  await page.getByRole("dialog").getByRole("button", { name: "Move to trash" }).click();
  await expect(row).toHaveCount(0);
  await page.getByRole("link", { name: "Trash" }).click();
  await expect(page).toHaveURL(/\/trash\/home$/);
  const trashed = page.getByRole("row", { name: /keep\.txt/ });
  await trashed.hover();
  await trashed.getByRole("button", { name: "Restore" }).first().click();
  await expect(page.getByRole("status")).toContainText("Restored keep.txt");
  await page.getByRole("link", { name: "My files" }).first().click();
  await expect(page.getByRole("row", { name: /keep\.txt/ })).toBeVisible();

  // Share it and open the link without an account.
  const restored = page.getByRole("row", { name: /keep\.txt/ });
  await restored.hover();
  await restored.getByRole("button", { name: "Share" }).click();
  await page.getByRole("dialog").getByRole("button", { name: "Create link" }).click();
  const link = await page.getByLabel("Share link").inputValue();
  expect(link).toMatch(/\/s\/[A-Za-z0-9_-]{22}$/);
  await page.getByRole("dialog").getByRole("button", { name: "Done" }).click();

  const guest = await browser.newContext();
  const guestPage = await guest.newPage();
  await guestPage.goto(link);
  await expect(guestPage.getByRole("heading", { name: "keep.txt" })).toBeVisible();
  const downloadPromise = guestPage.waitForEvent("download");
  await guestPage.getByRole("link", { name: "Download" }).click();
  const download = await downloadPromise;
  const chunks: Buffer[] = [];
  for await (const chunk of await download.createReadStream()) chunks.push(chunk as Buffer);
  expect(Buffer.concat(chunks).toString()).toBe("keep me");

  // Revoke it from the Links page; the link stops working.
  await page.getByRole("link", { name: "Links" }).click();
  const linkRow = page.getByRole("row", { name: /keep\.txt/ });
  await linkRow.getByRole("button", { name: "Revoke" }).click();
  await page.getByRole("dialog").getByRole("button", { name: "Revoke" }).click();
  await expect(linkRow).toHaveCount(0);
  await guestPage.reload();
  await expect(guestPage.getByText("This link doesn't work anymore.")).toBeVisible();
  await guest.close();
});

test("pair a second browser with a code, then sign it out", async ({ page, browser }) => {
  // The "TV": another browser with nobody signed in.
  const tvContext = await browser.newContext();
  const tv = await tvContext.newPage();
  await tv.goto("/");
  await tv.getByRole("button", { name: "Sign in with a code" }).click();
  const code = (await tv.getByLabel("Pairing code").textContent())?.trim() ?? "";
  expect(code).toMatch(/^[A-Z0-9]{4}-[A-Z0-9]{4}$/);
  await expect(tv.getByRole("img", { name: "QR code to approve this device" })).toBeVisible();

  // The admin approves it from their own session (as if they scanned the QR code).
  await page.goto(`/pair?code=${code}`);
  await page.getByLabel("Username").fill("admin");
  await page.getByLabel("Password").fill("e2e-password");
  await page.getByRole("button", { name: "Sign in", exact: true }).click();
  await expect(page.getByLabel("Code")).toHaveValue(code);
  await page.getByRole("button", { name: "Continue" }).click();
  await expect(page.getByText(/Sign in .+ as Admin\?/)).toBeVisible();
  await page.getByRole("button", { name: "Approve" }).click();
  await expect(page.getByRole("status")).toContainText("is now signed in");

  // The TV is in.
  await expect(tv).toHaveURL(/\/drive\/home$/, { timeout: 10_000 });
  await expect(tv.getByRole("button", { name: "Sign out" })).toBeVisible();

  // It shows up under Devices, and signing it out there ends its session.
  await page.getByRole("link", { name: "Devices" }).click();
  const tvRow = page.getByRole("row", { name: /paired with a code/ });
  await expect(tvRow).toBeVisible();
  await tvRow.getByRole("button", { name: "Sign out" }).click();
  await page.getByRole("dialog").getByRole("button", { name: "Sign out" }).click();
  await expect(tvRow).toHaveCount(0);
  await tvContext.close();
});
