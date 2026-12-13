/**
 * A review on the demo world: round 2 from the hand-off, round 1 as it was, more space, a pin by
 * pointing at the page, a reply, and both verdicts. Runs after the other specs, which read the
 * reviews still open.
 */
import { expect, type Page, test } from "@playwright/test";

const HAND_OFF = "/conversations/demo-thread-trial-end";
const ROUND_2 = `${HAND_OFF}?review=demo-msg-explainer-review-2`;
const LAYOUT = "/conversations/thr-demo-task-trials-layout?review=demo-msg-layout-review";

const questions = (page: Page) => page.getByRole("region", { name: "Questions on this review" });
const verdict = (page: Page) => page.getByRole("region", { name: "Verdict" });

test("Look at it opens round 2 with its flags; round 1 opens as it was, with its reason", async ({
	page,
}) => {
	await page.goto(HAND_OFF);
	await page.getByRole("button", { name: "Look at it" }).last().click();
	await expect(page).toHaveURL(/\?review=demo-msg-explainer-review-2$/);
	await expect(page.getByText("Review · Final · round 2")).toBeVisible();
	await expect(page.getByRole("button", { name: "Pin C on the warning email" })).toBeVisible();
	await expect(page.getByRole("button", { name: "Pin D on the trial-end page" })).toBeVisible();
	await expect(page.getByText("Changed since round 1")).toBeVisible();
	await expect(questions(page)).toContainText("Builder flagged · on the warning email");

	const back = page.getByRole("button", { name: /^Round 1 · rejected by you/ });
	await expect(back).toContainText("1 question still open there");
	await back.click();
	await expect(page).toHaveURL(/\?review=demo-msg-explainer-review-1$/);
	await expect(page.getByText("Review · Final · round 1")).toBeVisible();
	await expect(verdict(page)).toHaveText("Rejected · sent to Builder");
	await expect(
		page.getByText(/^Wrong direction\. Customers need the warning in the email/),
	).toBeVisible();
	await expect(page.getByRole("button", { name: "Pin A on the amount" })).toBeVisible();
	await expect(questions(page)).toContainText("1 open");
	await expect(questions(page)).toContainText("2 answered");
});

test("More space opens the page full width at a device size, and Done comes back", async ({
	page,
}) => {
	await page.goto(ROUND_2);
	await page.getByRole("button", { name: "More space" }).click();
	const phone = page.getByRole("button", { name: "Phone" });
	await phone.click();
	await expect(phone).toHaveAttribute("aria-pressed", "true");
	await expect
		.poll(async () => (await page.getByTitle("Live preview").boundingBox())?.width)
		.toBe(390);
	await expect(page.getByRole("button", { name: "Pin D on the trial-end page" })).toBeVisible();

	await page.getByRole("button", { name: "Done", exact: true }).click();
	await expect(questions(page)).toBeVisible();
});

test("pointing at the page's heading makes a pin and a row; a reply lands in the pin", async ({
	page,
}) => {
	await page.goto(ROUND_2);
	// Comment mode exposes the pointer layer; Use it (the default) passes clicks to the page.
	await page.getByRole("button", { name: "Comment" }).click();
	await page
		.getByRole("button", { name: "Point at something on the page" })
		.scrollIntoViewIfNeeded();
	// The page is covered by the pointer layer, so the click lands on it, over the heading.
	await page
		.frameLocator('iframe[title="Live preview"]')
		.frameLocator("iframe")
		.locator("h1")
		.click({ force: true, position: { x: 20, y: 10 } });

	const comment = page.getByRole("textbox", { name: "Comment", exact: true });
	await expect(comment).toBeFocused();
	await comment.fill("Should the heading say both dates?");
	await comment.press("Enter");

	const label = "“Your first bill: 2 September”";
	await expect(page.getByRole("button", { name: `Pin 1 on ${label}` })).toBeVisible();
	await expect(questions(page)).toContainText(`You asked · on ${label}`);
	await expect(questions(page)).toContainText("Should the heading say both dates?");

	const reply = page.getByRole("textbox", { name: "Reply" });
	await reply.fill("Or only the bill date.");
	await reply.press("Enter");
	await expect(reply).toHaveValue("");
	await expect(
		page.getByRole("paragraph").filter({ hasText: "Or only the bill date." }),
	).toBeVisible();
	await expect(questions(page)).toContainText("3 open");
});

test("a reject needs a reason, and goes back with it", async ({ page }) => {
	await page.goto(LAYOUT);
	await page.getByRole("button", { name: "Reject" }).click();
	const dialog = page.getByRole("dialog", { name: "Reject this review" });
	const send = dialog.getByRole("button", { name: "Reject and send" });
	await expect(send).toBeDisabled();
	await dialog.getByRole("textbox").fill("   ");
	await expect(send).toBeDisabled();

	await dialog.getByRole("textbox").fill("Price under the plan name, not above it.");
	await send.click();
	await expect(dialog).toBeHidden();
	await expect(verdict(page)).toHaveText("Rejected · sent to Designer");
	await expect(
		page.getByText("Price under the plan name, not above it.", { exact: true }),
	).toBeVisible();
});

test("approval shows unanswered comments and reports closure once the task finishes", async ({
	page,
}) => {
	await page.goto(ROUND_2);
	const row = page
		.getByRole("navigation", { name: "Sidebar" })
		.getByRole("button", { name: /^Trial-end confusion, three tickets/ });
	await expect(row.getByRole("img", { name: "Needs review" })).toHaveCount(0);
	await expect(verdict(page)).toContainText("3 open");

	await verdict(page).getByRole("button", { name: "Approve" }).click();
	await expect(verdict(page)).toHaveText("Approved · 1 unanswered comment");
	await page.reload();
	await expect(
		page.getByText("Builder · Explain what happens when a trial ends", { exact: true }),
	).toBeVisible();
	await expect(verdict(page)).toHaveText("Approved · 1 unanswered comment");
	await expect(page.getByRole("button", { name: "Pin C on the warning email" })).toBeVisible();

	// The demo server runs without agents, so record the task's later completion through the API.
	const completion = await page.request.post("/api/actions/edit_task", {
		headers: { "X-API-Key": "hyperidle-dev-local" },
		data: { id: "demo-task-explain-trial-end", state: "done" },
	});
	await expect(completion).toBeOK();
	await page.reload();
	await expect(verdict(page)).toHaveText("Approved · work item closed · 1 unanswered comment");

	await page.goto(HAND_OFF);
	await expect(
		page.getByRole("button", { name: /^Explain what happens when a trial ends/ }),
	).toContainText("Done");
});

test("Use it lets clicks reach the page; Comment intercepts them as pins; Escape returns to Use it", async ({
	page,
}) => {
	await page.route("**/review-switch-test.html", (route) =>
		route.fulfill({
			contentType: "text/html; charset=utf-8",
			body: `<!doctype html><html><head><meta charset="utf-8"></head><body>
<button id="b" onclick="this.textContent='Clicked!'">Click me</button>
</body></html>`,
		}),
	);

	await page.goto(HAND_OFF);
	const id = await page.evaluate(async () => {
		const res = await fetch("/api/actions/send_message", {
			method: "POST",
			headers: { "X-API-Key": "hyperidle-dev-local", "Content-Type": "application/json" },
			body: JSON.stringify({
				threadId: "demo-thread-trial-end",
				review: {
					title: "Switch test",
					reasoning: [],
					parts: [
						{
							id: "page",
							kind: "preview",
							label: "Live preview",
							title: "Switch test page",
							url: `${location.origin}/review-switch-test.html`,
						},
					],
				},
			}),
		}).then((r) => r.json());
		return res.data.message.id as string;
	});
	await page.goto(`${HAND_OFF}?review=${id}`);

	await expect(page.getByRole("button", { name: "Use it" })).toHaveAttribute(
		"aria-pressed",
		"true",
	);
	await expect(
		page.getByRole("button", { name: "Point at something on the page" }),
	).not.toBeVisible();

	const iframe = page.frameLocator('iframe[title="Live preview"]');
	await iframe.locator("#b").waitFor();
	// Chrome can send clicks to the iframe element itself until the iframe paints.
	await page.evaluate(
		() => new Promise((drawn) => requestAnimationFrame(() => requestAnimationFrame(drawn))),
	);
	await iframe.locator("#b").click();
	await expect(iframe.locator("#b")).toHaveText("Clicked!");
	await expect(page.getByRole("region", { name: "Questions on this review" })).not.toBeVisible();

	await page.getByRole("button", { name: "Comment" }).click();
	await expect(page.getByRole("button", { name: "Comment" })).toHaveAttribute(
		"aria-pressed",
		"true",
	);
	await expect(page.getByRole("button", { name: "Point at something on the page" })).toBeVisible();

	// Force the click through the locator's hit-test so the pointer layer receives it.
	await iframe.locator("#b").click({ force: true });
	const comment = page.getByRole("textbox", { name: "Comment", exact: true });
	await expect(comment).toBeFocused();

	// The isolated preview only supports pins on the whole page.
	await comment.fill("Whole page note");
	await comment.press("Enter");
	const pin = page.getByRole("button", { name: "Pin 1 on the page" });
	await expect(pin).toBeVisible();
	const bar = await page.getByRole("button", { name: "Comment", exact: true }).boundingBox();
	const at = await pin.boundingBox();
	expect(at && bar && at.y > bar.y + bar.height).toBe(true);

	await page.keyboard.press("Escape");
	await expect(page.getByRole("button", { name: "Use it" })).toHaveAttribute(
		"aria-pressed",
		"true",
	);
	await expect(
		page.getByRole("button", { name: "Point at something on the page" }),
	).not.toBeVisible();

	// The pointer covers only the page, so Use it stays clickable in Comment mode.
	await page.getByRole("button", { name: "Comment" }).click();
	await page.getByRole("button", { name: "Use it" }).click();
	await expect(
		page.getByRole("button", { name: "Point at something on the page" }),
	).not.toBeVisible();
});

test("a preview of a page from HyperIdle's own address runs sealed off from HyperIdle", async ({
	page,
}) => {
	await page.route("**/review-probe.html", (route) =>
		route.fulfill({
			contentType: "text/html; charset=utf-8",
			body: `<body><script>
const t = (f) => { try { f(); return "reached"; } catch { return "blocked"; } };
document.body.textContent = "parent: " + t(() => parent.document.title) + " · storage: " + t(() => localStorage.length);
</script></body>`,
		}),
	);
	await page.goto(HAND_OFF);
	const id = await page.evaluate(async () => {
		const res = await fetch("/api/actions/send_message", {
			method: "POST",
			headers: { "X-API-Key": "hyperidle-dev-local", "Content-Type": "application/json" },
			body: JSON.stringify({
				threadId: "demo-thread-trial-end",
				review: {
					title: "Probe",
					reasoning: [],
					parts: [
						{
							id: "page",
							kind: "preview",
							label: "Live preview",
							title: "Probe",
							url: `${location.origin}/review-probe.html`,
						},
					],
				},
			}),
		}).then((r) => r.json());
		return res.data.message.id as string;
	});
	await page.goto(`${HAND_OFF}?review=${id}`);
	await expect(page.frameLocator('iframe[title="Live preview"]').locator("body")).toHaveText(
		"parent: blocked · storage: blocked",
	);
});

test("a whole-page preview runs its script sealed: no way to HyperIdle, its storage or the network", async ({
	page,
}) => {
	const probe = `<p id="out">waiting</p><script>
const t = (f) => { try { f(); return "reached"; } catch { return "blocked"; } };
const said = "parent: " + t(() => parent.parent.document.title) + " · storage: " + t(() => localStorage.length);
fetch("/api/actions/open_user", { method: "POST" })
	.then(() => "network: reached", () => "network: blocked")
	.then((net) => { document.getElementById("out").textContent = said + " · " + net; });
</script>`;
	await page.goto(HAND_OFF);
	const id = await page.evaluate(async (html) => {
		const res = await fetch("/api/actions/send_message", {
			method: "POST",
			headers: { "X-API-Key": "hyperidle-dev-local", "Content-Type": "application/json" },
			body: JSON.stringify({
				threadId: "demo-thread-trial-end",
				review: {
					title: "Whole-page probe",
					reasoning: [],
					parts: [
						{
							id: "page",
							kind: "preview",
							label: "Live preview",
							title: "Probe",
							url: `data:text/html;charset=utf-8,${encodeURIComponent(html)}`,
						},
					],
				},
			}),
		}).then((r) => r.json());
		return res.data.message.id as string;
	}, probe);
	await page.goto(`${HAND_OFF}?review=${id}`);
	await expect(
		page.frameLocator('iframe[title="Live preview"]').frameLocator("iframe").locator("#out"),
	).toHaveText("parent: blocked · storage: blocked · network: blocked");
});

const ONBOARDING = "/conversations/demo-thread-onboarding-emails";
const DOC_REVIEW = `${ONBOARDING}?review=demo-msg-onboarding-doc-review`;

test("a text review part renders Markdown headings, bold, and lists and is read-only", async ({
	page,
}) => {
	await page.goto(DOC_REVIEW);
	const body = page.getByRole("region", { name: "The document's text" });
	await expect(body.getByRole("heading", { name: "First day", level: 2 })).toBeVisible();
	await expect(body.getByRole("heading", { name: "Week one", level: 2 })).toBeVisible();
	await expect(body.locator("strong")).toHaveText("welcome email");
	await expect(body.getByRole("list").getByRole("listitem")).toHaveText([
		"Book the onboarding call",
		"Walk through the product",
		"Set up their first team",
	]);
	await expect(body.getByText("## First day")).not.toBeVisible();
	await expect(body.locator("[contenteditable]")).toHaveAttribute("contenteditable", "false");
});

test("a text review part keeps single-line breaks between sentences", async ({ page }) => {
	await page.goto(DOC_REVIEW);
	const body = page.getByRole("region", { name: "The document's text" });
	const paragraph = body.getByRole("paragraph").filter({ hasText: "We send a welcome email" });
	await expect(paragraph).toHaveText(
		/^We send a welcome email on day 1\.\nTheir login link is in the email\.$/,
		{ useInnerText: true },
	);
});

test("selected words in a formatted text part keep their pin after reload", async ({ page }) => {
	await page.goto(DOC_REVIEW);
	const body = page.getByRole("region", { name: "The document's text" });
	const listItem = body.getByText("Book the onboarding call");
	await expect(listItem).toBeVisible();
	const words = await listItem.evaluate((el) => {
		const range = document.createRange();
		range.selectNodeContents(el);
		const selection = window.getSelection();
		selection?.removeAllRanges();
		selection?.addRange(range);
		const { x, y, width, height } = range.getBoundingClientRect();
		return { x, y, width, height };
	});
	await page.mouse.move(words.x + words.width / 2, words.y + words.height / 2);
	await page.mouse.up();
	const comment = page.getByRole("textbox", { name: "Comment", exact: true });
	await expect(comment).toBeFocused();
	await comment.fill("Include the booking link.");
	await comment.press("Enter");
	const pin = page.getByRole("button", { name: /Pin \d+ on “Book the onboarding call”/ });
	await expect(pin).toBeVisible();
	await page.reload();
	await expect(pin).toBeVisible();
	const at = await pin.boundingBox();
	const row = await listItem.boundingBox();
	expect(at && row && Math.abs(at.y + at.height / 2 - row.y - row.height / 2)).toBeLessThan(10);
});
