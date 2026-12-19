import { expect, test } from "@playwright/test";

test("a workflow from an example can have a step's trigger changed, and its row says so", async ({
	page,
}) => {
	await page.goto("/teams/Product");
	await page.getByRole("button", { name: "or start from an example" }).click();
	await page.getByRole("button", { name: "Codex checks Claude" }).click();
	await expect(page.getByText("When step 1 is done", { exact: true })).toBeVisible();

	await page.getByText("Do the work.", { exact: true }).click();
	await page.getByRole("button", { name: "At a time", exact: true }).click();
	await page.getByLabel("How often").selectOption("day");
	await page.getByLabel("Time", { exact: true }).fill("14:30");
	await page.getByRole("button", { name: "Save", exact: true }).click();

	await expect(page.getByText("Every day at 14:30", { exact: true })).toBeVisible();
	await page.reload();
	await expect(page.getByText("Every day at 14:30", { exact: true })).toBeVisible();
});
