import { expect, test } from "@playwright/test";

test("a selected part can start a workflow and show its current step", async ({ page }) => {
	await page.goto("/teams/Product");
	await page.getByRole("button", { name: "or start from an example" }).click();
	await page.getByRole("button", { name: "Codex reviews Claude" }).click();
	await expect(page.getByRole("heading", { name: "Second opinion" })).toBeVisible();

	const makeTask = async (title: string, parentTaskId?: string): Promise<string> => {
		const response = await page.request.post("/api/actions/edit_task", {
			headers: { "X-API-Key": "hyperidle-dev-local" },
			data: { title, teamId: "demo-team-product", parentTaskId },
		});
		const result = (await response.json()) as { data: { task: { id: string } } };
		return result.data.task.id;
	};
	const root = await makeTask("Work to review");
	const part = await makeTask("Review this part", root);
	await page.goto(`/work/${root}?part=${part}`);
	const selected = page.getByRole("heading", { name: "Review this part" });
	await selected.locator("..").getByRole("button", { name: "Put it through a workflow" }).click();
	await page.getByRole("button", { name: "Second opinion", exact: true }).click();
	await expect(page.getByRole("region", { name: "Workflow", exact: true })).toContainText(
		"step 1 of 2",
	);
});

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

test("a review step keeps its instructions readable in a narrow pane", async ({ page }) => {
	await page.setViewportSize({ width: 680, height: 850 });
	await page.goto("/teams/Product");
	await page.getByRole("button", { name: "or start from an example" }).click();
	await page.getByRole("button", { name: "Codex reviews Claude" }).click();
	const instruction = page.getByText("Review it against Done when.", { exact: true });
	await expect(instruction).toBeVisible();
	await expect
		.poll(() => instruction.evaluate((element) => element.scrollWidth <= element.clientWidth))
		.toBe(true);
});
