import { expect, test } from "@playwright/test";

test("log in, manage files, log out", async ({ page }) => {
  await page.goto("/");

  // Sign in.
  await page.getByLabel("Username").fill("admin");
  await page.getByLabel("Password").fill("e2e-password");
  await page.getByRole("button", { name: "Sign in" }).click();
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
  await page.getByRole("dialog").getByRole("button", { name: "Delete" }).click();
  await expect(page.getByText("This folder is empty.")).toBeVisible();

  // Shared space.
  await page.getByRole("link", { name: "Shared" }).click();
  await expect(page).toHaveURL(/\/drive\/shared$/);

  // Sign out.
  await page.getByRole("button", { name: "Sign out" }).click();
  await expect(page.getByRole("button", { name: "Sign in" })).toBeVisible();
});

test("wrong password shows an error", async ({ page }) => {
  await page.goto("/");
  await page.getByLabel("Username").fill("admin");
  await page.getByLabel("Password").fill("not the password");
  await page.getByRole("button", { name: "Sign in" }).click();
  await expect(page.getByRole("alert")).toHaveText("invalid username or password");
});

test("large files upload resumably", async ({ page }) => {
  await page.goto("/");
  await page.getByLabel("Username").fill("admin");
  await page.getByLabel("Password").fill("e2e-password");
  await page.getByRole("button", { name: "Sign in" }).click();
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
