/** First start on a fresh install: your name, your company's name, and your first conversation. */
import { expect, type Page, test } from "@playwright/test";

function act(page: Page, name: string, body: unknown): Promise<unknown> {
	return page.evaluate(
		async ([n, b]) =>
			fetch(`/api/actions/${n}`, {
				method: "POST",
				headers: { "X-API-Key": "hyperidle-dev-local", "Content-Type": "application/json" },
				body: JSON.stringify(b),
			}).then((r) => r.json()),
		[name, body] as const,
	);
}

test("a fresh install starts at first start, and Start talking lands in the first conversation", async ({
	page,
}) => {
	await page.goto("/conversations");
	await expect(page).toHaveURL(/\/start$/);
	await expect(page.getByRole("heading", { name: "HyperIdle", level: 1 })).toBeVisible();

	await page.getByRole("button", { name: "Join a shared workspace instead" }).click();
	await expect(page.getByText(/Joining happens in the HyperIdle desktop app/)).toBeVisible();
	await page.getByRole("button", { name: "Start a new team on this computer instead" }).click();

	await page.getByRole("textbox", { name: "Your name" }).fill("Ada Lovelace");
	await page.getByRole("textbox", { name: "Company name" }).fill("Product");
	await page.getByRole("button", { name: "Start talking" }).click();

	await expect(page).toHaveURL(/\/conversations\/[^/?]+\?first=1$/);
	await expect(page.getByRole("heading", { name: "Getting started" })).toBeVisible();
	// No pre-made agent sends a hello — the thread starts empty.
	const thread = page.getByRole("log", { name: "Messages" });
	await expect(thread).toBeEmpty();
	const reply = page.getByRole("textbox", { name: "Reply" });
	await expect(reply).toHaveValue("@claude ");
	await expect(reply).toBeFocused();

	// Without a reload, the new conversation stays live: the first start made you, and the page now
	// listens as you, so a message written elsewhere lands here as it is written.
	const threadId = new URL(page.url()).pathname.split("/").pop() ?? "";
	await act(page, "send_message", { threadId, text: "Written from elsewhere." });
	await expect(thread.getByText("Written from elsewhere.")).toBeVisible();

	// Started once: first start sends you on.
	await page.goto("/start");
	await expect(page).toHaveURL(/\/conversations\/[^/]+$/);
	await expect(reply).toHaveValue("");

	// With no documents yet, Knowledge opens nothing, so the conversation does not stay beside it; it
	// still shows the team's space, so the first one can be made.
	const sidebar = page.getByRole("navigation", { name: "Sidebar" });
	await sidebar.getByRole("button", { name: /^Knowledge/ }).click();
	await expect(page).toHaveURL(/\/knowledge$/);
	await expect(page.getByRole("heading", { name: "Getting started" })).toHaveCount(0);
	await sidebar.getByRole("button", { name: "New document in Product" }).click();
	await expect(page).toHaveURL(/\/knowledge\/[^/]+$/);
});
