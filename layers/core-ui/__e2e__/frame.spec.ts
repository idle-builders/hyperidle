/** The app's frame on the demo world: one sidebar on real data, and an address per screen. */
import { expect, test } from "@playwright/test";

test("the sidebar lists the demo world and every row is an address you can go back to", async ({
	page,
}) => {
	await page.goto("/");
	const sidebar = page.getByRole("navigation", { name: "Sidebar" });
	const handOff = sidebar.getByRole("button", { name: /^Trial-end confusion, three tickets/ });

	await expect(handOff).toBeVisible();
	await handOff.click();
	await expect(page).toHaveURL(/\/conversations\/demo-thread-trial-end$/);
	await expect(
		page.getByRole("heading", { name: "Trial-end confusion, three tickets" }),
	).toBeVisible();

	await expect(sidebar.getByRole("button", { name: "Notifications, 2 new" })).toBeVisible();

	// "You" counts what your page lists as waiting for you, no more and no less.
	await sidebar.getByText("4 waiting for you").click();
	await expect(page).toHaveURL(/\/people\/me$/);
	await expect(page.getByRole("heading", { name: /^Waiting for you\s*4$/ })).toBeVisible();
	await page.goBack();
	await expect(page).toHaveURL(/\/conversations\/demo-thread-trial-end$/);

	await sidebar.getByRole("button", { name: /^Work/ }).click();
	const trials = sidebar.getByRole("button", { name: /^Trials that convert without a call/ });
	await expect(trials).toBeVisible();

	await sidebar.getByRole("button", { name: "All teams" }).click();
	await page.getByRole("menuitem", { name: /^Support/ }).click();
	await expect(trials).toHaveCount(0);
	const refunds = sidebar.getByRole("button", { name: /^Refund wording/ });
	await expect(refunds).toBeVisible();

	await refunds.click();
	await expect(page).toHaveURL(/\/work\/demo-task-refund-wording$/);
	await page.reload();
	await expect(page).toHaveURL(/\/work\/demo-task-refund-wording$/);
	await expect(sidebar.getByRole("button", { name: /^Refund wording/ })).toHaveAttribute(
		"aria-current",
		"true",
	);

	await page.goBack();
	await page.goBack();
	await expect(page).toHaveURL(/\/conversations\/demo-thread-trial-end$/);
	await expect(
		page.getByRole("heading", { name: "Trial-end confusion, three tickets" }),
	).toBeVisible();
});

test("switching Conversations, Work and Knowledge opens the page you last had there, else the first one", async ({
	page,
}) => {
	const sidebar = page.getByRole("navigation", { name: "Sidebar" });
	const spine = (name: string) => sidebar.getByRole("button", { name: new RegExp(`^${name}`) });
	const firstRow = sidebar.locator(".nav-list .nrow").first();

	await page.goto("/");
	await expect(page).toHaveURL(/\/conversations\/[^/]+$/);
	await expect(firstRow).toHaveAttribute("aria-current", "true");

	await sidebar.getByRole("button", { name: /^Trial-end confusion, three tickets/ }).click();
	await spine("Work").click();
	await expect(page).toHaveURL(/\/work\/[^/]+$/);
	await expect(firstRow).toHaveAttribute("aria-current", "true");
	await sidebar.getByRole("button", { name: /^Refund wording/ }).click();

	await spine("Knowledge").click();
	await expect(page).toHaveURL(/\/knowledge\/[^/]+$/);
	await expect(sidebar.locator('.nav-list [aria-current="true"]').first()).toBeVisible();

	await spine("Conversations").click();
	await expect(page).toHaveURL(/\/conversations\/demo-thread-trial-end$/);
	await spine("Work").click();
	await expect(page).toHaveURL(/\/work\/demo-task-refund-wording$/);
});

test("a draft opens ready to write in, and switching lists still opens a page until you type", async ({
	page,
}) => {
	const sidebar = page.getByRole("navigation", { name: "Sidebar" });
	await page.goto("/knowledge/demo-doc-deploy-rule");
	await expect(page.getByText("✎ Editing")).toBeVisible();
	await sidebar.getByRole("button", { name: /^Work/ }).click();
	await expect(page).toHaveURL(/\/work\/[^/]+$/);
});

test("a page whose id does not exist says it did not load, and Try again asks once more", async ({
	page,
}) => {
	for (const [address, what] of [
		["/conversations/no-such-thread", "This thread"],
		["/conversations/demo-thread-trial-end?review=no-such-review", "This review"],
		["/work/no-such-task", "This task"],
		["/knowledge/no-such-document", "This document"],
		["/people/no-such-person", "This page"],
		["/teams/No such team", "This team"],
		["/plugins/no-such-plugin", "This plugin"],
	]) {
		await page.goto(address);
		const failed = page.getByRole("alert");
		await expect(failed).toContainText(`${what} did not load.`);
		await failed.getByRole("button", { name: "Try again" }).click();
		await expect(failed).toContainText("Tried again just now.");
	}
});

test("conversations archive into the collapsed fold, pin into My order, and stay on the thread", async ({
	page,
}) => {
	const sidebar = page.getByRole("navigation", { name: "Sidebar" });
	const head = page.locator(".thread-head");
	await page.goto("/conversations/demo-thread-trial-end");
	await expect(head.getByRole("button", { name: "Pin" })).toBeVisible();
	await expect(head.getByRole("button", { name: "Archive" })).toHaveCount(0);
	await page.goto("/conversations/demo-thread-ten-days");
	await expect(head.getByRole("button", { name: "Archive", exact: true })).toBeVisible();

	// Archive stays on the same thread and moves it into the Archived fold (auto-unfolded while viewing).
	await head.getByRole("button", { name: "Archive", exact: true }).click();
	await expect(page).toHaveURL(/\/conversations\/demo-thread-ten-days$/);
	await expect(head.getByRole("button", { name: "Unarchive", exact: true })).toBeVisible();

	const fold = sidebar.getByRole("button", { name: /^Archived/ });
	await expect(fold).toHaveAttribute("aria-expanded", "true");
	await fold.click();
	await expect(fold).toHaveAttribute("aria-expanded", "false");

	// Pin and switch to My order: Pinned strip appears with no Archived fold.
	await head.getByRole("button", { name: "Pin", exact: true }).click();
	await expect(head.getByRole("button", { name: "Pinned", exact: true })).toBeVisible();
	await sidebar.getByRole("button", { name: "My order", exact: true }).click();
	await expect(sidebar.getByText("Pinned", { exact: true })).toBeVisible();
	await expect(sidebar.getByRole("button", { name: /^Archived/ })).toHaveCount(0);

	// Switch back to Inbox and clean up state.
	await sidebar.getByRole("button", { name: "Inbox", exact: true }).click();
	await head.getByRole("button", { name: "Pinned", exact: true }).click();
	await head.getByRole("button", { name: "Unarchive", exact: true }).click();
	await expect(head.getByRole("button", { name: "Archive", exact: true })).toBeVisible();
});

test("archiving finished work changes team counts and keeps it reachable in My order", async ({
	page,
}) => {
	const sidebar = page.getByRole("navigation", { name: "Sidebar" });
	const warnings: string[] = [];
	page.on("console", (msg) => {
		if (msg.type() === "error" && msg.text().includes("same key")) warnings.push(msg.text());
	});
	await page.goto("/work/demo-task-utc");
	const task = sidebar.getByRole("button", { name: /^Trial dates normalised to UTC/ });
	await expect(task).toBeVisible();
	const all = sidebar.getByRole("button", { name: "All teams" });
	await all.click();
	await expect(page.getByRole("menuitem", { name: /^Product/ })).toContainText("7 tasks");
	await all.click();
	await task.hover();
	await sidebar
		.locator(".nrow-wrap")
		.filter({ has: page.getByText("Trial dates normalised to UTC", { exact: true }) })
		.getByRole("button", { name: "Archive" })
		.click();
	await expect(sidebar.getByRole("button", { name: /^Archived/ })).toHaveAttribute(
		"aria-expanded",
		"true",
	);
	await all.click();
	await expect(page.getByRole("menuitem", { name: /^Product/ })).toContainText("6 tasks");
	await all.click();
	await sidebar.getByRole("button", { name: "My order" }).click();
	await expect(sidebar.getByRole("button", { name: /^Archived/ })).toHaveCount(0);
	await expect(sidebar.locator(".nrow").last()).toContainText("Trial dates normalised to UTC");
	await page.getByRole("button", { name: "Unarchive", exact: true }).click();
	await expect(
		page.locator(".tbox").getByRole("button", { name: "Archive", exact: true }),
	).toBeVisible();
	expect(warnings).toEqual([]);
});

test("Knowledge shows drafts in Inbox and opens Library when navigating to a filed document", async ({
	page,
}) => {
	const sidebar = page.getByRole("navigation", { name: "Sidebar" });
	await page.goto("/knowledge/demo-doc-deploy-rule");
	await expect(sidebar.getByText("draft by Facilitation")).toBeVisible();
	const library = sidebar.getByRole("button", { name: /^Library/ });
	await expect(library).toHaveAttribute("aria-expanded", "false");
	await library.click();
	await library.click();
	await sidebar.getByRole("button", { name: "Tree", exact: true }).click();
	await expect(library).toHaveCount(0);
	await sidebar.getByText("What a clean feature looks like", { exact: true }).click();
	await sidebar.getByRole("button", { name: "Inbox", exact: true }).click();
	await expect(library).toHaveAttribute("aria-expanded", "true");
	await expect(sidebar.getByText("What a clean feature looks like", { exact: true })).toBeVisible();
});
