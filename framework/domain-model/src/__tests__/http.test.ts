import { Hono } from "hono";
import { hc } from "hono/client";
import { expect, test } from "vitest";
import { z } from "zod";
import { validateBody } from "../http.js";

const body = z.object({
	name: z
		.string()
		.transform(async (value) => value.trim())
		.pipe(z.string().min(1)),
});
const app = new Hono().post("/", validateBody(body), (c) => {
	const parsed: { name: string } = c.req.valid("json");
	return c.json(parsed);
});
function send(text: string) {
	return app.request("/", {
		method: "POST",
		headers: { "content-type": "application/json" },
		body: text,
	});
}
test("the handler receives the transformed body after async validation", async () => {
	const res = await send('{"name":" Ada ","extra":true}');
	expect(await res.json()).toEqual({ name: "Ada" });
});
test("a rejected body carries validation issues at the failing field", async () => {
	const res = await send('{"name":" "}');
	expect(res.status).toBe(400);
	expect(await res.json()).toMatchObject({
		error: "Validation failed",
		code: "VALIDATION_ERROR",
		details: { issues: [{ path: ["name"], code: "too_small" }] },
	});
});
test("malformed JSON is rejected before schema parsing", async () => {
	const res = await send("{");
	expect(res.status).toBe(400);
	expect(await res.text()).toBe("Malformed JSON in request body");
});

test("the client sends schema input and the handler reads transformed output", async () => {
	const route = new Hono().post(
		"/",
		validateBody(z.object({ count: z.string().transform(Number) })),
		(c) => c.json({ total: c.req.valid("json").count + 1 }),
	);
	const client = hc<typeof route>("http://localhost", { fetch: route.request.bind(route) });
	const res = await client.index.$post({ json: { count: "41" } });
	expect(await res.json()).toEqual({ total: 42 });
});
