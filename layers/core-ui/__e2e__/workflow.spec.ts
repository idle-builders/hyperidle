import { expect, test } from "@playwright/test";

test("a workflow schedule survives saving it without changes", async ({ page }) => {
	await page.goto("/teams/Product");
	await page.getByRole("button", { name: "or start from an example" }).click();
	await page.getByRole("button", { name: "Upgrade dependencies every Monday" }).click();
	await page.getByRole("button", { name: "Change", exact: true }).click();
	const every = page.getByLabel("How often");
	await every.selectOption("day");
	await page.getByLabel("Time", { exact: true }).fill("14:30");
	await page.getByRole("button", { name: "Save", exact: true }).click();
	const schedule = page.getByText("every day at 14:30", { exact: true });
	await expect(schedule).toBeVisible();

	await page.getByRole("button", { name: "Change", exact: true }).click();
	await page.getByRole("button", { name: "Save", exact: true }).click();
	await page.reload();
	await expect(schedule).toBeVisible();
});
