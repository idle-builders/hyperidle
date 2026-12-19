import type { ActionResult, EditWorkflowInput, WorkflowView } from "@hyperidle/domain-model";
import { type APIRequestContext, expect, test } from "@playwright/test";

async function workflowAction(
	request: APIRequestContext,
	name: "edit_workflow" | "search_workflows",
	data: EditWorkflowInput | { ids: string[] },
) {
	const response = await request.post(`/api/actions/${name}`, {
		headers: { "X-API-Key": "hyperidle-dev-local" },
		data,
	});
	const result: ActionResult<WorkflowView[]> = await response.json();
	const workflow = result.ok ? result.data[0] : undefined;
	if (!workflow) throw new Error(JSON.stringify(result));
	return workflow;
}

test("editing prompts keeps manual, filtered event and unfiltered chain triggers", async ({
	page,
	request,
}) => {
	const id = crypto.randomUUID();
	const who = { type: "program", program: "claude" } as const;
	const wf = await workflowAction(request, "edit_workflow", {
		add: [
			{
				teamId: "demo-team-product",
				name: "Trigger editing",
				steps: [
					{
						id,
						who,
						prompt: "Watch a task",
						event: "task.changed",
						filter: { objectId: id, state: "blocked" },
					},
					{ who, prompt: "Run by hand" },
					{ who, prompt: "Follow any change", event: "task.changed", filter: { step: id } },
				],
			},
		],
	});
	await page.setViewportSize({ width: 760, height: 800 });
	await page.goto(`/workflows/${wf.id}`);
	for (const prompt of ["Watch a task", "Run by hand", "Follow any change"]) {
		await page.getByText(prompt, { exact: true }).click();
		await page.getByRole("textbox", { name: "Prompt", exact: true }).fill(`${prompt} edited`);
		await page.getByRole("button", { name: "Save", exact: true }).click();
		await expect(page.getByText(`${prompt} edited`, { exact: true })).toBeVisible();
	}
	const saved = await workflowAction(request, "search_workflows", { ids: [wf.id] });
	expect(saved.steps.map(({ event, filter }) => ({ event, filter }))).toEqual(
		wf.steps.map(({ event, filter }) => ({ event, filter })),
	);
});

test("a workflow from an example can have a step's trigger changed, and its row says so", async ({
	page,
}) => {
	await page.goto("/teams/Product");
	await page.getByRole("button", { name: "or start from an example" }).click();
	await page.getByRole("button", { name: "Ship a change" }).click();
	await expect(page.getByText("When step 1 is done", { exact: true })).toBeVisible();
	await expect(page.getByText(/Back to 1 when stopped/)).toBeVisible();

	await page.getByText(/^Build what the task asks/).click();
	await page.getByRole("button", { name: "At a time", exact: true }).click();
	await page.getByLabel("How often").selectOption("day");
	await page.getByLabel("Time (UTC)", { exact: true }).fill("14:30");
	await page.getByRole("button", { name: "Save", exact: true }).click();

	await expect(page.getByText("Every day at 14:30 UTC", { exact: true })).toBeVisible();
	await expect(page.getByText(/Back to 1 when stopped/)).toHaveCount(0);
	await page.reload();
	await expect(page.getByText("Every day at 14:30 UTC", { exact: true })).toBeVisible();
});
