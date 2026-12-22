import type { HyperIdleDb } from "@hyperidle/db";
import { SendMessageInputSchema } from "@hyperidle/domain-model";
import { type HyperIdleEnv, validateBody } from "@hyperidle/domain-model/http";
import type { EventBus } from "@hyperidle/event-bus";
import { listRequests, readMessage, readThreadWindow } from "@hyperidle/thread";
import { type Context, Hono } from "hono";
import z from "zod";
import type { ActionContext } from "../actions/action.js";
import { NOBODY } from "../middleware/auth.js";

const id = z.string().min(1);
const cursor = z.strictObject({ createdAt: z.iso.datetime(), id });
const requestsInput = z.strictObject({
	limit: z.number().int().min(1).max(50).default(20),
	before: z.strictObject({ createdAt: z.iso.datetime({ offset: true }), messageId: id }).optional(),
});
const windowInput = z
	.strictObject({
		id,
		around: id.optional(),
		before: cursor.optional(),
		after: cursor.optional(),
		limit: z.number().int().min(1).max(80).default(40),
	})
	.refine(({ around, before, after }) => [around, before, after].filter(Boolean).length <= 1, {
		message: "Choose at most one of around, before, or after",
	});
const detailInput = z.union([
	z.strictObject({ threadId: id, messageId: id }),
	z.strictObject({ threadId: id, clientKey: SendMessageInputSchema.shape.clientKey.unwrap() }),
]);
const MAX_DETAIL_BYTES = 8 * 1024 * 1024;

export function createThreadReadRoutes(
	db: HyperIdleDb,
	eventBus: EventBus,
	deps: Parameters<typeof readThreadWindow>[2],
): Hono<HyperIdleEnv> {
	const router = new Hono<HyperIdleEnv>();
	const context = (c: Context<HyperIdleEnv>): ActionContext => ({
		actor: c.get("userId"),
		db,
		eventBus,
		now: new Date().toISOString(),
	});

	router.use("*", async (c, next) => {
		if (c.get("userId") === NOBODY) {
			return c.json(
				{
					ok: false,
					problems: [
						{
							code: "no_person",
							message: "This key belongs to no one yet. Start HyperIdle or join a team first.",
						},
					],
				},
				403,
			);
		}
		await next();
	});
	router.post("/list_requests", validateBody(requestsInput), async (c) => {
		return c.json(await listRequests(context(c), c.req.valid("json"), deps));
	});
	router.post("/read_thread_window", validateBody(windowInput), async (c) => {
		const result = await readThreadWindow(context(c), c.req.valid("json"), deps);
		return c.json(result, result.ok ? 200 : 422);
	});
	router.post("/read_message", validateBody(detailInput), async (c) => {
		const result = await readMessage(context(c), c.req.valid("json"), deps);
		if (!result.ok) return c.json(result, 422);
		const body = JSON.stringify(result);
		if (Buffer.byteLength(body) > MAX_DETAIL_BYTES) {
			return c.json(
				{
					ok: false,
					problems: [
						{ code: "message_too_large", message: "Message exceeds the read size limit." },
					],
				},
				422,
			);
		}
		return c.body(body, 200, { "Content-Type": "application/json" });
	});
	return router;
}
