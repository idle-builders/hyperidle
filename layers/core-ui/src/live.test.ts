import { afterEach, beforeEach, expect, it, vi } from "vitest";

const { post } = vi.hoisted(() => ({ post: vi.fn() }));
vi.mock("./api", () => ({ post }));

class FakeSocket {
	static readonly OPEN = 1;
	readonly readyState = FakeSocket.OPEN;
	onopen?: () => void;
	onclose?: () => void;
	onmessage?: (event: { data: string }) => void;
	send = vi.fn();
	close = vi.fn();

	constructor() {
		sockets.push(this);
	}
}

const sockets: FakeSocket[] = [];

beforeEach(() => {
	vi.resetModules();
	post.mockReset();
	sockets.length = 0;
	vi.useFakeTimers();
	vi.stubGlobal("WebSocket", FakeSocket);
	vi.stubGlobal("window", { location: { protocol: "http:", host: "localhost" } });
});

afterEach(() => {
	vi.useRealTimers();
	vi.unstubAllGlobals();
});

it("ignores invalid frames and delivers the next update", async () => {
	post.mockResolvedValue(Response.json({ token: "token" }));
	const { listen } = await import("./live");
	const nudge = vi.fn();
	listen(["tasks"], nudge);
	await vi.advanceTimersByTimeAsync(0);
	const socket = sockets[0];
	socket.onmessage?.({ data: "null" });
	socket.onmessage?.({ data: "{{" });
	socket.onmessage?.({ data: '{"type":"update","topic":"tasks"}' });
	expect(nudge).toHaveBeenCalledOnce();
});

it("abandons a pending connection when the last listener leaves", async () => {
	let reply!: (response: Response) => void;
	post.mockReturnValue(
		new Promise<Response>((resolve) => {
			reply = resolve;
		}),
	);
	const { listen } = await import("./live");
	listen(["tasks"], vi.fn())();
	reply(Response.json({ token: "old" }));
	await vi.advanceTimersByTimeAsync(0);
	expect(sockets).toHaveLength(0);
});

it("cancels the old retry when listeners leave, even if new ones arrive", async () => {
	post.mockResolvedValue(new Response(null, { status: 503 }));
	const { listen } = await import("./live");
	const stop = listen(["tasks"], vi.fn());
	await vi.advanceTimersByTimeAsync(500);
	stop();
	listen(["tasks"], vi.fn());
	await vi.advanceTimersByTimeAsync(500);
	expect(post).toHaveBeenCalledTimes(2);
});

it.each([
	["invalid JSON", () => new Response("{")],
	["a non-string token", () => Response.json({ token: {} })],
])("retries a token response with %s", async (_, response) => {
	post.mockResolvedValueOnce(response());
	post.mockResolvedValueOnce(Response.json({ token: "good" }));
	const { listen } = await import("./live");
	listen(["tasks"], vi.fn());
	await vi.advanceTimersByTimeAsync(0);
	expect(sockets).toHaveLength(0);
	await vi.advanceTimersByTimeAsync(1000);
	expect(sockets).toHaveLength(1);
});

it("ignores events from a closed socket after a new listener connects", async () => {
	post.mockImplementation(() => Promise.resolve(Response.json({ token: "token" })));
	const { listen } = await import("./live");
	const stop = listen(["tasks"], vi.fn());
	await vi.advanceTimersByTimeAsync(0);
	stop();
	const nudge = vi.fn();
	listen(["tasks"], nudge);
	await vi.advanceTimersByTimeAsync(0);

	expect(sockets).toHaveLength(2);
	const [old, current] = sockets;
	const update = { data: '{"type":"update","topic":"tasks"}' };
	old.onopen?.();
	old.onclose?.();
	old.onmessage?.(update);
	current.onopen?.();
	current.onmessage?.(update);
	expect(old.close).toHaveBeenCalledOnce();
	expect(current.send).toHaveBeenCalledExactlyOnceWith('{"type":"subscribe","topic":"tasks"}');
	expect(nudge).toHaveBeenCalledOnce();
});

it("does not treat a fresh connection as a reconnect when reconnect nudge unsubscribes the last listener", async () => {
	post.mockImplementation(() => Promise.resolve(Response.json({ token: "token" })));
	const { listen } = await import("./live");
	let stopFirst!: () => void;
	stopFirst = listen(["tasks"], () => stopFirst());
	await vi.advanceTimersByTimeAsync(0);
	sockets[0].onopen?.();
	sockets[0].onclose?.();
	await vi.advanceTimersByTimeAsync(1000);
	// Reconnect opens and its nudge unsubscribes the last listener, closing sockets[1].
	sockets[1].onopen?.();
	expect(sockets[1].close).toHaveBeenCalledOnce();

	// A later fresh listener should not receive a spurious reconnect nudge on initial open.
	const freshNudge = vi.fn();
	listen(["tasks"], freshNudge);
	await vi.advanceTimersByTimeAsync(0);
	sockets[2].onopen?.();
	expect(freshNudge).not.toHaveBeenCalled();
});
